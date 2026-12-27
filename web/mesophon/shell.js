// The page: pairing, or the board shell (sidebar, list, detail), and the
// Settings dialog. Layout is CSS; the breakpoint only chooses which list
// shape to draw.
import { html, useEffect, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { Shin } from "./shin.js";
import { swipeAway, swipeBack } from "./swipe.js";
import { NowList, BoardList, FindList, SentList, ColumnTabs, lastSeen } from "./lists.js";
import { Detail, HostChips } from "./detail.js";
import { needsYou } from "./board.js";
import { NewTicket, QuickNew, StartSheet, CardSheet, AwaySheet } from "./compose.js";
import { NoteSheet } from "./notepad.js";
import { ProposalSheet } from "./dialogs.js";
import { Pill, linkLabel } from "./pill.js";
import { THEMES } from "./themes.js";

// Subscribe during the commit, not after paint: a fast boot can emit before
// a deferred effect runs, and that change would never reach the page.
function useStore(store) {
  const [, setVersion] = useState(0);
  const seen = store.version;
  useLayoutEffect(() => {
    const unsubscribe = store.subscribe(() => setVersion(store.version));
    if (store.version !== seen) setVersion(store.version);
    return unsubscribe;
  }, [store]);
}

const breakpoint = () =>
  matchMedia("(max-width: 700px)").matches
    ? "phone"
    : matchMedia("(max-width: 1100px)").matches
      ? "tablet"
      : "desktop";

function useBreakpoint() {
  const [bp, setBp] = useState(breakpoint);
  useEffect(() => {
    const update = () => setBp(breakpoint());
    addEventListener("resize", update);
    return () => removeEventListener("resize", update);
  }, []);
  return bp;
}

const lightOf = (store) =>
  !store.live && !store.calm
    ? "dim"
    : store.board?.tickets.some(needsYou)
      ? "attn"
      : "calm";

// While the page boots (store.boot() has not said whether a board is paired
// here): neither the pairing page nor the board. A slow boot shows the shin.
function Booting({ store, hidden }) {
  return html`<div id="booting" class="booting" hidden=${hidden} aria-busy="true">
    <${Shin} size="medium" scale=${4} mood="awake" light="dim" />
    ${!hidden && html`<p id="connection" role="status" class="sr-only">${store.status}</p>`}</div>`;
}

function PairProgress({ sent }) {
  // Connect is available only once this page has loaded.
  const step = sent ? 2 : 1;
  return html`<ol class="pair-progress" id="connection" role="status">
    ${["This page", "This phone's keys", "Your board"].map((label, i) => html`
      <li aria-current=${i === step ? "step" : undefined}>
        ${i < step ? html`<${Icon} name="check" />`
          : i === step ? html`<${Icon} name="spinner" size=${14} cls="spin" />`
          : html`<span class="hop-dot"></span>`}
        ${label}${i === step && html`<span class="sr-only"> in progress</span>`}
      </li>`)}
  </ol>`;
}

function Pairing({ store, hidden, phone }) {
  const busy = phone && !hidden && !store.pairReady && store.base && !store.active;
  const back = html`<button id="cancel-pair" type="button" class="btn" hidden=${!store.canReturn}
    onClick=${() => store.returnToBoard()}>Back to board</button>`;
  const pane = useRef(null);
  useLayoutEffect(() => {
    if (hidden || !phone) return;
    // The user may have scrolled down to the steps before tapping a field.
    const el = pane.current;
    el.scrollTop = 0;
    const resize = new ResizeObserver(() => {
      if (el.querySelector("#pair-form :focus")) el.scrollTop = 0;
    });
    resize.observe(el);
    return () => resize.disconnect();
  }, [hidden, phone, busy]);
  return html`<section id="onboarding" ref=${pane} hidden=${hidden} aria-labelledby="welcome-title">
    <div class="onboarding-inner">
      <${Shin} size="medium" scale=${phone ? 3 : 5} light="calm" />
      <h1 id="welcome-title">Remote Control</h1>
      ${busy ? html`
        <p class="onboarding-hero">Pairing…</p>
        <${PairProgress} sent=${store.base.reached} />
        ${back}
      ` : html`<${PairForm} store=${store} phone=${phone} hidden=${hidden} back=${back} />`}
    </div>
  </section>`;
}

function PairForm({ store, phone, hidden, back }) {
  const steps = html`<ol class="steps">
    <li><span class="step">1</span><span>In mesimon, press <kbd>Esc</kbd>, then <strong>Remote Control</strong>.</span></li>
    <li><span class="step">2</span><span>Choose <strong>Set up your phone</strong>, then <strong>Show the QR code</strong>.</span></li>
    <li><span class="step">3</span><span>Scan its QR code with your camera, or type the code. It works once, for ten minutes.</span></li>
  </ol>`;
  const tip = store.install.apple && !store.install.standalone && html`<p class="onboarding-tip" id="install-tip"><${Icon} name="smartphone" size=${phone ? 16 : 14} /><span>On iPhone or iPad, add this page to your Home Screen first (Share, then Add to Home Screen), then pair from there: the Home Screen app keeps its own pairing.</span></p>`;
  // A code failure gives the headline, next step and any extra help in order.
  const [title, detail, help] = store.codeNotice && store.status === store.codeNotice ? store.status.split("\n") : [store.status];
  const quiet = phone && (!title || store.status === store.linkStatus);
  const status = !hidden && html`<p id="connection" role=${detail ? "alert" : "status"} dir="auto"
    class=${quiet ? "sr-only" : "onboarding-status"}>
    ${detail ? html`<strong>${title}</strong> ${detail}` : title || "Open Remote Control on your computer, then pair with its code."}
  </p>`;
  return html`
    <p class="onboarding-hero">Your board,<br />in your pocket.</p>
    ${!phone && html`
      <p class="onboarding-lede">Pair this browser with mesimon on your machine. What passes between them is sealed end to end.</p>
      ${steps}
      ${help && html`<p class="onboarding-note">${help}</p>`}
      ${tip}
    `}
    <form id="pair-form" onSubmit=${(e) => { e.preventDefault(); store.pair(); }}>
      <label class="field"><span class="pair-label">Pairing code</span><textarea id="code" rows="2" maxlength="80" autocomplete="off"
        autocapitalize="characters" spellcheck="false" required placeholder="XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX"
        value=${store.pairCode}
        onInput=${(e) => { store.editPairCode(e.currentTarget.value); }}
        onKeyDown=${(e) => {
          if (e.key === "Enter" && !e.isComposing) {
            e.preventDefault();
            if (store.pairReady) e.currentTarget.form.requestSubmit();
          }
        }}></textarea></label>
      ${phone && status}
      <label class="field"><span class=${phone ? "sr-only" : ""}>Device name <span class="muted">(optional)</span></span>
        <input id="device-name" maxlength="64" dir="auto" placeholder=${phone ? "Device name (optional)" : "My browser"}
          autocomplete="off" value=${store.deviceName} onInput=${(e) => { store.deviceName = e.currentTarget.value; }} /></label>
      <div class="pair-actions">
        ${back}
        <button id="pair" class="btn btn-pri" type="submit" disabled=${!store.pairReady}>Connect</button>
      </div>
    </form>
    ${phone ? html`
      <details class="pair-help">
        <summary><${Icon} name="chevronRight" width=${1.8} />Where do I get a code?</summary>
        ${steps}
        ${help && html`<p>${help}</p>`}
      </details>
      ${tip}
      <p class="onboarding-note"><${Icon} name="lock" size=${16} /><span>What passes between this phone and your computer is sealed end to end.</span></p>
    ` : html`
      ${status}
      <p class="onboarding-note"><${Icon} name="lock" size=${14} /><span>The relay only passes sealed envelopes. It cannot read your board or your prompts.</span></p>
    `}
  `;
}

const needsCount = (board) => (board ? board.tickets.filter(needsYou).length : 0);
// One view's button, in the sidebar and in the phone's tab bar: its icon,
// its word and whatever counts beside it.
const modeTab = (store, mode, id, m, icon, label, extra) => html`<button id=${id} type="button" class="mode" data-mode=${m}
      aria-pressed=${String(mode === m)} onClick=${() => store.setMode(m)}>
      <${Icon} name=${icon} size=${22} width=${1.8} /><span>${label}</span>${extra}</button>`;

function ModeButtons({ store, board }) {
  const mode = board?.mode || store.pendingMode || "agents";
  const needs = needsCount(board);
  const unsettled = store.unsettledCount;
  return html`
    ${modeTab(store, mode, undefined, "agents", "inbox", "Inbox", needs > 0 && html`<span class="badge">${needs}</span>`)}
    ${modeTab(store, mode, undefined, "board", "kanban", "Board", board && html`<span class="count">${board.tickets.length}</span>`)}
    ${modeTab(store, mode, undefined, "sent", "send", "Sent",
      unsettled > 0 && html`<span class="badge badge-quiet" aria-label=${`${unsettled} not landed yet`}>${unsettled}</span>`)}`;
}

// The narrow screen's tab bar: on a phone (T-2120), a floating pill with
// Inbox, Board and Find, and a round New ticket button beside it (Settings
// opens from the header's connection chip). Tablets keep the five-button bar.
function TabBar({ store, board, phone = false }) {
  const rawMode = board?.mode || store.pendingMode || "agents";
  const mode = phone && rawMode === "sent" ? "find" : rawMode;
  const needs = needsCount(board);
  if (phone)
    return html`
      <div class="mode-pill">
        ${modeTab(store, mode, "agents-mode", "agents", "inbox", "Inbox", needs > 0 && html`<span class="badge">${needs}</span>`)}
        ${modeTab(store, mode, "board-mode", "board", "kanban", "Board", null)}
        ${modeTab(store, mode, "find-mode", "find", "search", "Find", null)}
      </div>
      <button id="new-ticket-fab" type="button" class="mode-fab" disabled=${!board || !store.filesHere} aria-label="New ticket"
        onClick=${() => store.openComposer(mode === "board" ? board.column : undefined)}><${Icon} name="plus" size=${20} width=${2.2} /></button>`;
  return html`
    ${modeTab(store, mode, "agents-mode", "agents", "inbox", "Inbox", needs > 0 && html`<span class="badge">${needs}</span>`)}
    ${modeTab(store, mode, "board-mode", "board", "kanban", "Board", null)}
    <button id="new-ticket-fab" type="button" class="mode mode-new" disabled=${!board || !store.filesHere} aria-label="New ticket"
      onClick=${() => store.openComposer(mode === "board" ? board.column : undefined)}><span class="mode-disc"><${Icon} name="plus" size=${20} width=${2.4} /></span></button>
    ${modeTab(store, mode, "find-mode", "find", "search", "Find", null)}
    <button id="settings-mode" type="button" class="mode" aria-haspopup="dialog" onClick=${() => store.openSettings(true)}>
      <${Icon} name="settings" size=${22} width=${1.8} /><span>Settings</span></button>`;
}

// The desktop's New ticket: it starts in the draft's own column, or the
// board's default.
function NewTicketButton({ store, board, id, cls }) {
  return html`<button id=${id} type="button" class=${cls} disabled=${!board || !store.filesHere}
    onClick=${() => store.openComposer()}>
    <${Icon} name="plus" size=${18} width=${2.4} /><span>New ticket</span></button>`;
}

// One line at a time, above the tab bar: what just happened to a ticket.
// A swipe sends it off sooner (T-628).
function Toast({ store }) {
  const toast = store.toast?.inline ? undefined : store.toast;
  const body = useRef();
  useLayoutEffect(() => body.current && swipeAway(body.current, () => store.dismissToast()), [toast?.id]);
  return html`<div id="toast" class="toast" role="status" aria-live="polite">${toast &&
    html`<p class="toast-body swipe" data-acts-on=${JSON.stringify(["toast", toast.id])} key=${toast.id} ref=${body}>${toast.tick && html`<${Tick} state=${toast.tick} />`}<span>${toast.text}</span>${toast.action &&
      html`<button id="toast-action" data-press="action" type="button" class="btn toast-action" onClick=${() => store.toastAction()}>${toast.action.label}</button>`}</p>`}</div>`;
}

function Hop({ icon, name, state, ok }) {
  return html`<li class="hop"><span class="hop-icon"><${Icon} name=${icon} size=${18} width=${1.8} /></span>
    <span class="hop-text"><span class="hop-name">${name}</span><span class="hop-state">${state}</span></span>
    <span class=${`hop-dot${ok ? " ok" : ""}`} aria-hidden="true"></span></li>`;
}

// Home screen (T-497): the browser's own install prompt where it has one,
// the Share sheet's words on iPhone and iPad, nothing once installed.
function Install({ store }) {
  const { prompt, standalone, apple } = store.install;
  if (standalone) return null;
  if (prompt)
    return html`<button id="install" type="button" class="set-row" onClick=${() => store.installApp()}>
      <span class="set-icon"><${Icon} name="download" size=${16} /></span><span class="set-label">Add to Home Screen</span></button>`;
  if (apple)
    return html`<p id="install-note" class="side-note set-note"><${Icon} name="download" size=${13} /><span>To open it like an app: Share, then Add to Home Screen. The Home Screen app keeps its own pairing.</span></p>`;
  return null;
}

// The three hops and what travels between them (T-506), in the Settings
// dialog (T-548). What is out of reach is already the pill's word;
// the pill opens the dialog that says why.
function About({ store }) {
  const link = store.link;
  const seen = lastSeen(store.board);
  const terminal = {
    live: "Live",
    connecting: "Connecting…",
    asleep: seen ? `Out of reach · last seen ${seen}` : "Out of reach",
    relay: "Unknown while the relay is unreachable",
    nonet: "Unknown while this browser is offline",
  }[link];
  return html`<section id="about" class="settings-about" aria-labelledby="about-heading">
    <h3 id="about-heading" class="set-head">Connection</h3>
    <ol class="hops">
      <${Hop} icon="smartphone" name="This browser" state=${store.online ? "Online" : "No connection"} ok=${store.online} />
      <${Hop} icon="cloud" name="Relay" state=${link === "relay" ? "Unreachable" : link === "nonet" ? "Unknown" : "Reachable"} ok=${!["relay", "nonet"].includes(link)} />
      <${Hop} icon="terminal" name="Your terminal" state=${terminal} ok=${link === "live"} />
    </ol>
    ${link === "asleep" && html`<p class="side-note">Your machine may be asleep, or mesimon isn’t running. If this lasts, check that the board still lists this browser under Remote Control.</p>`}
    <p class="side-note"><${Icon} name="lock" size=${13} /><span>End-to-end encrypted. The relay routes sealed envelopes it cannot read.</span></p>
  </section>`;
}

function Notifications({ store }) {
  const appleTab = store.install.apple && !store.install.standalone;
  const relayState = store.pushRelayState;
  const relayOff = relayState === "unsupported" || relayState === "clear_only";
  const probing = relayState === "probing" || relayState === "unknown";
  const offlineProbe = probing && (store.kept || !store.online);
  const browserOff = !appleTab && !relayOff && !probing && !store.browserSupportsPush;
  const permDenied = typeof Notification !== "undefined" && Notification.permission === "denied";
  const alerts =
    typeof Notification === "undefined"
      ? "Unavailable"
      : Notification.permission === "granted"
        ? "On"
        : permDenied
          ? "Blocked"
          : "Off";
  const boards = store.boardRows.filter((b) => !b.revoked);
  const masterNote = store.pushNotice
    ? store.pushNotice
    : permDenied && !store.pushEnabled
      ? "Blocked in browser or phone settings"
      : store.pushBusy
        ? "Updating…"
        : store.pushEnabled
          ? "Quiet while you’re active on that board"
          : offlineProbe
            ? "Offline — reconnect to turn on"
            : store.pushClearFailed()
              ? "Off here, not yet confirmed by the relay"
              : "When an agent needs you and you’re away";
  const inPageAlertsRow = html`<button id="alerts" type="button" class="set-row" onClick=${() => store.enableAlerts()}>
    <span class="set-icon"><${Icon} name="bell" size=${16} /></span>
    <span class="set-label">Alerts while this page is open${store.alertStatus && html`<small id="alert-status">${store.alertStatus}</small>`}</span>
    <span class="set-value">${alerts}</span>
  </button>`;
  return html`<section id="notifications" class="settings-notifications" aria-labelledby="notifications-heading">
    <h3 id="notifications-heading" class="set-head">Notifications</h3>
    <div class="set-list">
      ${appleTab
        ? html`<div id="notify-home-screen" class="set-row">
            <span class="set-icon"><${Icon} name="bell" size=${16} /></span>
            <span class="set-label">Add mesimon to your Home Screen<small>Tap Share, then Add to Home Screen, to turn on phone notifications.</small></span>
          </div>`
        : relayOff
          ? html`<div id="notify-unavailable" class="set-row">
              <span class="set-icon"><${Icon} name="bell" size=${16} /></span>
              <span class="set-label">Notify this phone<small>Not available on this relay</small></span>
            </div>
            ${inPageAlertsRow}`
          : browserOff
            ? html`<div id="notify-unsupported" class="set-row">
                <span class="set-icon"><${Icon} name="bell" size=${16} /></span>
                <span class="set-label">Notify this phone<small>Not supported in this browser</small></span>
              </div>
              ${inPageAlertsRow}`
            : html`<label class="set-row" for="notify-phone">
                <span class="set-icon"><${Icon} name="bell" size=${16} /></span>
                <span class="set-label">Notify this phone<small id="notify-status">${probing && !offlineProbe ? "Checking relay…" : masterNote}</small></span>
                <input id="notify-phone" type="checkbox" role="switch"
                  checked=${store.pushEnabled}
                  disabled=${(probing && !store.pushEnabled) || store.pushBusy || (permDenied && !store.pushEnabled)}
                  onChange=${(e) => store.setNotifyPhone(e.currentTarget.checked)} />
              </label>
              ${store.pushEnabled && boards.map((b) => {
                const name = (store.showsBoard(b) && store.board?.title) || b.title || "Paired board";
                const on = store.boardPushEnabled(b.pin.board);
                const words = store.boardPushStatusWords(b);
                const stateId = `push-board-state-${b.pin.board}`;
                return html`<label class="set-row" key=${b.pin.board} data-acts-on=${JSON.stringify(["push-board", b.pin.board])}>
                  <span class="set-icon"><${Icon} name="terminal" size=${16} /></span>
                  <span class="set-label"><span dir="auto">${name}</span><small id=${stateId} class="push-board-state">${words}</small></span>
                  <input type="checkbox" role="switch" class="push-board-toggle" data-press="board-push"
                    aria-label=${`Notify for ${name}`} aria-describedby=${stateId}
                    checked=${on}
                    disabled=${store.pushBusy}
                    onChange=${(e) => store.setBoardPush(b.pin.board, e.currentTarget.checked)} />
                </label>`;
              })}
              ${(store.pushRetryOffered || store.pushRetrying) && html`<button id="notify-retry" type="button" class="set-row"
                  disabled=${store.pushRetrying || store.pushBusy}
                  onClick=${() => store.retryPush()}>
                  <span class="set-icon"><${Icon} name="refresh" size=${16} /></span>
                  <span class="set-label">Try again<small id="notify-retry-status" role="status">${store.pushRetrying ? "Trying…" : "Also retries by itself while this page is open"}</small></span>
                </button>`}
              ${store.pushEnabled && html`<label class="set-row" for="notify-finished">
                  <span class="set-icon"><${Icon} name="circleCheck" size=${16} /></span>
                  <span class="set-label">Finished turns too<small>Also notify when an agent finishes a turn</small></span>
                  <input id="notify-finished" type="checkbox" role="switch"
                    checked=${store.pushFinishedTurns}
                    disabled=${store.pushBusy}
                    onChange=${(e) => store.setPushFinishedTurns(e.currentTarget.checked)} />
                </label>
                <label class="set-row" for="notify-hide-details">
                  <span class="set-icon"><${Icon} name="lock" size=${16} /></span>
                  <span class="set-label">Hide details<small>Hide board names, ticket titles and hand reasons on the lock screen</small></span>
                  <input id="notify-hide-details" type="checkbox" role="switch"
                    checked=${store.pushHideDetails}
                    disabled=${store.pushBusy}
                    onChange=${(e) => store.setPushHideDetails(e.currentTarget.checked)} />
                </label>
                <button id="notify-test" type="button" class="set-row"
                  disabled=${!store.canSendPushTest}
                  onClick=${() => store.sendPushTest()}>
                  <span class="set-icon"><${Icon} name="send" size=${16} /></span>
                  <span class="set-label">Send a test${store.pushTestNote && html`<small id="notify-test-status">${store.pushTestNote}</small>`}</span>
                  <${Icon} name="chevronRight" size=${16} cls="set-chev" />
                </button>`}`}
    </div>
    ${!appleTab && !relayOff && !browserOff && html`<p id="notify-disclosure" class="side-note"><${Icon} name="lock" size=${13} /><span>Your computer encrypts alerts before sending. The relay holds the push address and sees timing and size, as does Apple, Google or Mozilla. Your phone’s OS may store delivered alerts in plaintext; Hide details applies to future alerts.</span></p>`}
  </section>`;
}

// The build this page runs (T-1866), as the relay named it when the page
// opened: its release and core commit. A newer one the relay serves since
// is offered here, and loads only when pressed.
const buildWords = (build) =>
  build ? [build.version, build.sha.slice(0, 8), build.dirty && "modified", build.kept && "kept copy"].filter(Boolean).join(" · ") : "Unknown";
function Build({ store }) {
  const newer = store.buildWaiting;
  if (newer)
    return html`<button id="build" type="button" class="set-row" onClick=${() => store.loadNewer()}>
      <span class="set-icon"><${Icon} name="download" size=${16} /></span>
      <span class="set-label">Load the new version<small>This page runs ${buildWords(store.build)}</small></span>
      <span class="set-value">${buildWords(newer)}</span></button>`;
  return html`<div id="build" class="set-row">
    <span class="set-icon"><${Icon} name="smartphone" size=${16} /></span>
    <span class="set-label">Version</span>
    <span class="set-value">${buildWords(store.build)}</span></div>`;
}

// The computer's own mesimon (T-1994), beside this page's version: what it
// runs, and from here the board's `U` onto a newer file at its path, or its
// update offer, installed and restarted onto. A first press asks, a second
// sends. Only a live board says any of it; an older terminal says nothing.
function Terminal({ store }) {
  const host = store.live ? store.board?.hostUpdate : undefined;
  if (!host) return null;
  const icon = (name = "terminal", cls = "") => html`<span class="set-icon"><${Icon} name=${name} size=${16} cls=${cls} /></span>`;
  const running = `Running ${host.build}`;
  if (host.stage || (store.restartAsked && !store.restartAsked.taken))
    return html`<div id="terminal-build" class="set-row" role="status">${icon("spinner", "spin")}
      <span class="set-label">${host.stage === "installing" ? `Installing ${host.release || "the new version"}…` : "Restarting your terminal…"}<small>Agents keep running</small></span></div>`;
  const armed = store.restartArmed;
  const ask = (kind, words, yes) => html`<div id=${`terminal-${kind}`} class="set-row set-ask">${icon()}
    <span class="set-label">${words}<small>Agents keep running. Boards open there reload.</small></span>
    <button id=${`terminal-${kind}-yes`} type="button" class="btn btn-quiet" onClick=${() => store.restartHost(kind)}>${yes}</button>
    <button id=${`terminal-${kind}-keep`} type="button" class="btn btn-quiet" onClick=${() => store.armRestart(undefined)}>Keep</button></div>`;
  const rows = [];
  // The newer file at its path: a rebuild, an install, a brew upgrade.
  if (host.rebuilt && host.restartable)
    rows.push(armed === "restart"
      ? ask("restart", "Restart mesimon on your computer?", "Restart")
      : html`<button id="terminal-restart" type="button" class="set-row" onClick=${() => store.armRestart("restart")}>${icon()}
          <span class="set-label">A new mesimon is on your computer<small>${running}</small></span>
          <span class="set-value">Restart</span></button>`);
  else
    rows.push(html`<div id="terminal-build" class="set-row">${icon()}
      <span class="set-label">Your terminal${host.rebuilt
        ? html`<small>A new mesimon is on it · U on its board restarts on it</small>`
        : host.failed && html`<small>${`Not restarted: ${host.failed}`}</small>`}</span>
      <span class="set-value">${host.build}</span></div>`);
  // A newer release, published: installed from here unless brew owns it.
  // Never beside a newer file at the path, which is run first (N2): the
  // offer was weighed against the build that runs.
  if (host.release && !host.rebuilt) {
    if (host.brew || !host.restartable)
      rows.push(html`<div id="terminal-release" class="set-row">${icon("download")}
        <span class="set-label">${`${host.release} is out`}<small>${host.brew
          ? "brew upgrade mesimon on your computer installs it"
          : "Install it from the board on your computer"}</small></span></div>`);
    else
      rows.push(armed === "install"
        ? ask("install", `Install ${host.release} and restart?`, "Install")
        : html`<button id="terminal-release" type="button" class="set-row" onClick=${() => store.armRestart("install")}>${icon("download")}
            <span class="set-label">${`${host.release} is out`}<small>${running}</small></span>
            <span class="set-value">Install</span></button>`);
  }
  // What the last press became, here: a phone's toast sits under this sheet.
  if (store.restartSaid)
    rows.push(html`<div id="terminal-said" class="set-row" role="status">${icon()}
      <span class="set-label">${store.restartSaid}</span></div>`);
  return rows;
}

// The page's theme (T-1208): following the terminal's by default, or one
// of the terminal's own themes, or the device's appearance. Each tile is
// drawn in its own theme's colours.
function ThemePicker({ store }) {
  const follows = store.theme === "terminal";
  const terminal = store.board?.terminalTheme;
  const worn = THEMES.find((t) => t.id === terminal);
  // The tile of the theme on the page is marked (T-1219): following, it is
  // the terminal's, or System until the terminal says one.
  const on = (id) => (follows ? store.worn === id : store.theme === id);
  const pick = (id) => store.setTheme(id);
  return html`<section class="theme-picker" aria-label="Theme">
    <label class="setting-switch">
      <span>Follow the terminal<small>${follows
        ? worn
          ? `Wearing ${worn.name}, as your terminal does.`
          : store.worn !== "system"
            ? "Your terminal has not said its theme yet: the one it last wore meanwhile."
            : "Your terminal has not said its theme yet: the device’s appearance meanwhile."
        : "Wear the theme your terminal wears."}</small></span>
      <input id="theme-follow" type="checkbox" role="switch" checked=${follows}
        onChange=${(e) => pick(e.currentTarget.checked ? "terminal" : worn?.id || "system")} />
    </label>
    <div class="theme-grid" role="radiogroup" aria-label="Themes">
      <button type="button" class="theme-tile theme-system" role="radio" data-theme-id="system"
        aria-checked=${String(on("system"))} onClick=${() => pick("system")}>
        <span class="theme-pv theme-pv-split" aria-hidden="true"><span></span><span></span></span>
        <span class="theme-name">System<small>Graphite or Chalk</small></span></button>
      ${THEMES.map((t) => html`<button type="button" key=${t.id} class="theme-tile" role="radio" data-theme-id=${t.id}
        aria-checked=${String(on(t.id))}
        onClick=${() => pick(t.id)}>
        <span class="theme-pv" aria-hidden="true" style=${{ background: t.bg }}>
          ${[t.attn, t.calm, t.dim].map((dot, i) => html`<span class="theme-row" key=${i} style=${{ background: t.card, borderLeftColor: t.tags[i] }}>
            <i style=${{ background: dot }}></i><b style=${{ background: t.ink }}></b></span>`)}
        </span>
        <span class="theme-name">${t.name}<small>${t.about}</small></span></button>`)}
    </div>
  </section>`;
}

// Settings (T-548): a dialog the sidebar's foot opens, so the sidebar holds
// only the boards and the views. Always drawn, open or not, so the theme
// control is in the page from the first frame.
function Settings({ store, bp }) {
  const ref = useRef();
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (store.settingsOpen && !dialog.open) dialog.showModal();
    if (!store.settingsOpen && dialog.open) dialog.close();
  });
  const close = () => store.openSettings(false);
  // Its rows, or the Theme page a row opens (T-1208). The picker is drawn
  // on either, so the theme control is in the page from the first frame.
  const themed = store.settingsPage === "theme";
  const follows = store.theme === "terminal";
  const wornName = store.theme === "system" ? "System" : THEMES.find((t) => t.id === store.theme)?.name || "System";
  return html`<dialog id="settings-sheet" class="compose settings-sheet" ref=${ref} aria-labelledby="settings-heading"
      onCancel=${(e) => {
        e.preventDefault();
        close();
      }}
      onClose=${close}
      onClick=${(e) => {
        if (e.target === e.currentTarget) close();
      }}>
    <div class="compose-form">
      <header class="compose-head">
        ${themed
          ? html`<button id="settings-back" type="button" class="btn btn-quiet settings-back" onClick=${() => store.showSettingsPage("")}>
              <${Icon} name="chevronLeft" size=${18} width=${2.2} /><span>Settings</span></button>`
          : html`<span></span>`}
        <h2 id="settings-heading" tabindex="-1" autofocus>${themed ? "Theme" : "Settings"}</h2>
        <button id="settings-done" type="button" class="btn btn-quiet compose-send-top" onClick=${close}>Done</button>
      </header>
      <div class="compose-body settings" data-page=${themed ? "theme" : "home"}>
        <div class="settings-home" hidden=${themed}>
          <h3 class="set-head">This device</h3>
          <div class="set-list">
            <button id="settings-theme" type="button" class="set-row" onClick=${() => store.showSettingsPage("theme")}>
              <span class="set-icon"><${Icon} name="palette" size=${16} /></span>
              <span class="set-label">Theme</span>
              <span class="set-value">${follows ? "Follows the terminal" : wornName}</span>
              <${Icon} name="chevronRight" size=${16} cls="set-chev" /></button>
            <div id="settings-density" class="set-row" hidden=${bp === "phone"}>
              <span class="set-icon"><${Icon} name="sliders" size=${16} /></span>
              <span class="set-label">Density</span>
              <div class="segmented density" role="group" aria-label="Density">
                ${["compact", "comfortable"].map((d) => html`<button id=${`density-${d}`} type="button" key=${d}
                  class=${store.density === d ? "on" : ""} aria-pressed=${String(store.density === d)}
                  onClick=${() => store.setDensity(d)}>${d === "compact" ? "Compact" : "Comfortable"}</button>`)}
              </div>
            </div>
            ${store.canTap && html`<label class="set-row">
              <span class="set-icon"><${Icon} name="vibrate" size=${16} /></span>
              <span class="set-label">Haptics<small>A tap when an answer lands</small></span>
              <input id="haptics" type="checkbox" role="switch" checked=${store.haptics}
                onChange=${(e) => store.setHaptics(e.currentTarget.checked)} /></label>`}
            <${Install} store=${store} />
          </div>
          <${Notifications} store=${store} />
          <${About} store=${store} />
          <div class="set-list">
            <button id="forget" type="button" class="set-row set-danger" onClick=${() => store.forget()}>
              <span class="set-icon"><${Icon} name="leave" size=${16} /></span>
              <span class="set-label">Forget this browser</span></button>
          </div>
          <h3 class="set-head">About</h3>
          <div class="set-list">
            <${Build} store=${store} />
            <${Terminal} store=${store} />
            <a id="release-notes" class="set-row" href="https://github.com/amitozalvo/mesimon/blob/main/CHANGELOG.md" target="_blank" rel="noopener noreferrer">
              <span class="set-icon"><${Icon} name="file" size=${16} /></span>
              <span class="set-label">Release notes</span>
              <${Icon} name="chevronRight" size=${16} cls="set-chev" /></a>
          </div>
        </div>
        <div class="settings-theme" hidden=${!themed}>
          <${ThemePicker} store=${store} />
        </div>
      </div>
    </div>
  </dialog>`;
}

// The board's name under the brand is the picker (T-510): a press lists
// every paired board and the way to pair one more, and each board's bin
// forgets that one on this browser after a second word (T-673). The drawer
// a phone or a tablet opens from the header lists them already (T-699), so
// there the name is only words.
// The board's name is the sidebar's title (T-1219): the product's word above
// it named a board called mesimon twice.
function BoardPicker({ store, drawer }) {
  const open = store.boardMenuOpen;
  if (drawer)
    return html`<span class="side-title side-pick-name">${store.board?.title || store.active?.title || "Paired board"}</span>`;
  return html`<button id="board-picker" type="button" class="side-title side-pick" aria-haspopup="menu"
    aria-expanded=${String(open)} aria-controls="board-list" onClick=${() => store.openBoardMenu(!open)}>
    <span class="side-pick-name">${store.board?.title || store.active?.title || "Paired board"}</span>
    <${Icon} name="chevronDown" size=${12} width=${2.4} /></button>`;
}

// In the drawer the list is part of the page, not a menu over it.
function BoardMenu({ store, drawer }) {
  // One row per board, however many of its computers are paired (T-1618).
  const boards = store.boardRows;
  const link = store.link;
  const item = drawer ? undefined : "menuitem";
  return html`<div id="board-list" class="board-menu" role=${drawer ? "group" : "menu"} aria-label="Paired boards">
    ${boards.map((b) => {
      const name = b.title || "Paired board";
      if (store.forgetting === b.pin.board)
        return html`<div role=${drawer ? undefined : "none"} class="side-board side-board-ask" key=${b.pin.board} data-acts-on=${JSON.stringify(["board-row", b.pin.board])}>
          <span class="side-board-name">Forget ${name} here?</span>
          <button type="button" role=${item} class="btn btn-quiet btn-danger side-board-yes" data-press="forget-confirm"
            onClick=${() => store.forgetBoard(b.pin.board)}>Forget</button>
          <button type="button" role=${item} class="btn btn-quiet side-board-no" data-press="forget-keep"
            onClick=${() => store.askForget(undefined)}>Keep</button>
        </div>`;
      const shown = store.showsBoard(b);
      return html`<div role=${drawer ? undefined : "none"} class="side-board-row" key=${b.pin.board} data-acts-on=${JSON.stringify(["board-row", b.pin.board])}>
        <button type="button" role=${item} class="side-board" data-press="switch"
          aria-current=${String(shown)} onClick=${() => store.switchBoard(shown ? store.active.pin.board : b.pin.board)}>
          <span class=${`hop-dot${shown && store.live ? " ok" : ""}`} aria-hidden="true"></span>
          <span class="side-board-name">${name}</span>
          <span class="side-board-state">${b.revoked ? "Access removed" : shown ? linkLabel[link] : ""}</span>
        </button>
        <button type="button" role=${item} class="icon-btn side-board-forget" data-press="forget-ask" aria-label=${`Forget ${name} on this browser`}
          title="Forget" onClick=${() => store.askForget(b.pin.board)}><${Icon} name="trash" size=${16} /></button>
      </div>`;
    })}
    <button id="add-board" type="button" role=${item} class="side-board side-board-add" onClick=${() => store.showPairing()}>
      <${Icon} name="plus" size=${16} /><span class="side-board-name">Pair a board</span></button>
  </div>`;
}

function Sidebar({ store, bp }) {
  const open = store.sheetOpen && bp !== "desktop";
  return html`
    ${open && html`<button type="button" class="scrim" aria-label="Close boards and settings" onClick=${() => store.openSheet(false)}></button>`}
    <aside id="sidebar" class=${open ? "open" : ""} aria-label="Boards and settings">
      <div class="side-brand">
        <${Shin} scale=${3} light=${lightOf(store)} />
        <span class="side-brand-text"><${BoardPicker} store=${store} drawer=${open} /></span>
        <button id="side-toggle" type="button" class="icon-btn side-toggle" aria-expanded=${String(!store.rail)}
          aria-label=${store.rail ? "Expand the sidebar" : "Collapse the sidebar"} title=${store.rail ? "Expand" : "Collapse"}
          onClick=${() => store.setRail(!store.rail)}><${Icon} name="panelLeft" size=${18} /></button>
        <button type="button" class="icon-btn side-close" aria-label="Close" onClick=${() => store.openSheet(false)}><${Icon} name="x" size=${20} /></button>
      </div>
      ${bp === "desktop" && html`<div class="side-link"><${Pill} store=${store} id="link-pill" compact=${store.rail} /></div>`}
      ${(open || store.boardMenuOpen) && html`<${BoardMenu} store=${store} drawer=${open} />`}
      <nav class="side-nav" aria-label="View"><${ModeButtons} store=${store} board=${store.board} /></nav>
      <div class="side-foot">
        <button id="settings" type="button" class="mode" aria-haspopup="dialog" title="Settings"
          onClick=${() => store.openSettings(true)}>
          <${Icon} name="settings" size=${22} width=${1.8} /><span>Settings</span></button>
      </div>
    </aside>`;
}

// A swipe across the phone's Board (T-624): mostly sideways and long enough
// to mean it, one finger. A swipe to the left brings the next column.
const SWIPE = 56;
function useSwipe(on, step) {
  const from = useRef(null);
  if (!on) return {};
  // Spelled in lowercase: Preact lowercases an event's name only where the
  // element has the `on…` property, and a browser without touch lacks it.
  return {
    ontouchstart: (e) => {
      const t = e.touches.length === 1 ? e.touches[0] : null;
      from.current = t && { x: t.clientX, y: t.clientY };
    },
    ontouchend: (e) => {
      const start = from.current;
      from.current = null;
      const t = e.changedTouches[0];
      if (!start || !t || e.touches.length) return;
      const dx = t.clientX - start.x;
      const dy = t.clientY - start.y;
      if (Math.abs(dx) >= SWIPE && Math.abs(dx) > 2 * Math.abs(dy)) step(dx < 0 ? 1 : -1);
    },
    ontouchcancel: () => {
      from.current = null;
    },
  };
}

function WorkList({ store, bp }) {
  const board = store.board;
  const phone = bp === "phone";
  const rawMode = board?.mode || store.pendingMode || "agents";
  const mode = phone && rawMode === "sent" ? "find" : rawMode;
  const sent = mode === "sent" || (phone && mode === "find") ? store.sentCount : 0;
  const list = useRef();
  // A page narrowed to a phone folds Sent into Find and shows no search field
  // outside Find, so any unseen filter words go (`Store.setMode` alike).
  useLayoutEffect(() => {
    if (phone && board?.mode === "sent") store.setMode("find");
    else if (phone && mode !== "find" && board?.search) store.setSearch("");
  }, [store, board, board?.mode, mode, phone]);
  // A list hidden behind the phone's detail view forgets its scroll offset;
  // put back the reader's place whenever the list shows again. Sent reads
  // like a conversation: it opens at the newest, by the bar.
  useLayoutEffect(() => {
    const node = list.current;
    if (!node || !board || !node.getClientRects().length) return;
    if (phone && mode === "find" && store.scrollToSent) {
      const targetId = typeof store.scrollToSent === "string" ? store.scrollToSent : "";
      store.scrollToSent = false;
      const section = node.querySelector("#find-sent");
      const item = targetId
        ? [...node.querySelectorAll("#find-sent .sent-item")].find((el) => el.dataset.id === targetId)
        : undefined;
      if (section || item) {
        const listTop = node.getBoundingClientRect().top;
        const yOf = (el, edge = "top") => el.getBoundingClientRect()[edge] - listTop + node.scrollTop;
        let want = section ? Math.max(0, yOf(section) - 8) : 0;
        if (item) {
          const top = yOf(item), bottom = yOf(item, "bottom");
          if (!section || bottom > want + node.clientHeight - 8) want = Math.max(0, top - 12);
        }
        node.scrollTop = want;
        board.scroll.find = node.scrollTop;
        if (item) {
          item.tabIndex = -1;
          item.focus({ preventScroll: true });
        }
        return;
      }
    }
    if (!phone && mode === "sent" && typeof store.scrollToSent === "string") {
      const targetId = store.scrollToSent;
      store.scrollToSent = false;
      const item = [...node.querySelectorAll(".sent-item")].find((el) => el.dataset.id === targetId);
      if (item) {
        const listTop = node.getBoundingClientRect().top;
        const top = item.getBoundingClientRect().top - listTop + node.scrollTop;
        const bottom = item.getBoundingClientRect().bottom - listTop + node.scrollTop;
        const maxScroll = Math.max(0, node.scrollHeight - node.clientHeight);
        node.scrollTop = bottom <= maxScroll + node.clientHeight && top >= maxScroll
          ? node.scrollHeight
          : Math.max(0, top - 12);
        item.tabIndex = -1;
        item.focus({ preventScroll: true });
        return;
      }
    }
    node.scrollTop = mode === "sent" ? node.scrollHeight : board.scroll[mode];
  }, [store, board, mode, store.detailOpen, bp, phone, sent]);
  const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
  // Now counts its agents, and the tickets in Recently created as new (T-668).
  const now = mode === "agents" && board?.sections();
  const agents = now ? Object.values(now).flat().filter((t) => t.agent || t.helpers?.length).length : 0;
  const fresh = now ? now.created.length : 0;
  const count = !board
    ? ""
    : mode === "agents"
      ? [plural(agents, "agent"), fresh && `${fresh} new`].filter(Boolean).join(" · ")
      : mode === "board"
        ? plural(board.visible().length, "ticket")
        : mode === "find"
          ? "tickets"
          : `${sent} sent`;
  const loading = store.screen === "shell" && store.active && !board;
  const swipe = useSwipe(mode === "board" && phone && !!board, (step) => store.stepColumn(step));
  return html`<section id="work-list" aria-label="Work list" inert=${(phone && store.detailOpen) || undefined}>
    <div class="list-tools">
      <div class="list-heading">
        <h2 id="list-title">${{ agents: "Inbox", board: "Board", sent: "Sent", find: "Find" }[mode]}</h2>
        <span id="count">${count}</span>
        ${board?.cached && !(bp === "phone" && store.outSaid && !store.calm) && html`<span class="chip chip-quiet">As of ${lastSeen(board)}</span>`}
        ${bp === "desktop" && html`<${NewTicketButton} store=${store} board=${board} id="new-ticket" cls="btn btn-pri new-ticket" />`}
      </div>
      <${HostChips} store=${store} />
      ${(mode === "find" || (mode !== "sent" && !phone)) && html`<label class="search"><${Icon} name="search" size=${16} /><span class="sr-only">Find a ticket</span>
            <input id="search" type="search" placeholder=${mode === "find" ? (phone ? "A ticket, a key, a word" : "A ticket, a key, or something to do") : "Find a ticket…"} value=${board?.search || ""}
              onInput=${(e) => store.setSearch(e.currentTarget.value)} /></label>`}
      ${mode === "board" && phone && board && html`<${ColumnTabs} store=${store} board=${board} />`}
    </div>
    <nav id="tickets" aria-label=${mode === "sent" ? "Sent tickets" : "Tickets"} ref=${list} ...${swipe}
      onScroll=${(e) => {
        if (board && e.currentTarget.getClientRects().length) board.scroll[mode] = e.currentTarget.scrollTop;
      }}>
      ${board
        ? mode === "agents"
          ? html`<${NowList} store=${store} board=${board} live=${store.live} phone=${phone} />`
          : mode === "board"
            ? html`<${BoardList} store=${store} board=${board} bp=${bp} />`
            : mode === "find"
              ? html`<${FindList} store=${store} board=${board} phone=${phone} />`
              : html`<${SentList} store=${store} board=${board} />`
        : loading && html`<div class="loading"><${Shin} size="medium" scale=${4} mood="awake" light="dim" />${!store.refused && html`<p>Reaching your board…</p>`}</div>`}
    </nav>
    ${board && mode === "sent" && html`<${QuickNew} store=${store} />`}
    <nav id="modes" aria-label="View"><${TabBar} store=${store} board=${board} phone=${phone} /></nav>
  </section>`;
}

// The line under the header: the page's own words (a save that failed, a
// board too big, a board forgotten). How the link stands is the pill's alone
// (T-1656), so those words are read to a screen reader and not drawn.
function Strip({ store }) {
  if (store.status === store.linkStatus)
    return html`<p id="connection" role="status" class="sr-only">${store.status}</p>`;
  return html`<p id="connection" role="status" class="strip"><span>${store.status}</span></p>`;
}

const SLIDE_MS = 360;

function Shell({ store, bp, hidden }) {
  const board = store.board;
  const phone = bp === "phone";
  const rawMode = board?.mode || store.pendingMode || "agents";
  const mode = phone && rawMode === "sent" ? "find" : rawMode;
  const title = board?.title || store.active?.title || "Paired board";
  const activeId = store.active?.pin.board;
  const shellRef = useRef(null);
  const slideRef = useRef({ timer: 0, fallback: 0, wasOpen: store.detailOpen, wasBoardId: activeId, dismissing: false });

  useLayoutEffect(() => {
    const shell = shellRef.current;
    const detail = shell?.querySelector("#detail");
    const state = slideRef.current;
    if (!shell || !detail) return;
    const clearTimers = () => {
      clearTimeout(state.timer);
      clearTimeout(state.fallback);
      state.timer = state.fallback = 0;
    };
    const resetSlide = () => {
      clearTimers();
      state.dismissing = false;
      delete shell.dataset.slide;
      shell.style.removeProperty("--detail-drag");
      shell.style.removeProperty("--detail-open");
    };
    const syncScroll = () => {
      const tickets = shell.querySelector("#tickets");
      const b = store.board;
      if (!tickets || !b) return;
      const m = phone && b.mode === "sent" ? "find" : b.mode;
      tickets.scrollTop = m === "sent" ? tickets.scrollHeight : b.scroll[m];
    };
    const settleAfter = (ms = SLIDE_MS) => {
      clearTimeout(state.timer);
      state.timer = setTimeout(() => {
        state.timer = 0;
        state.dismissing = false;
        delete shell.dataset.slide;
      }, ms);
    };
    const onEnd = (event) => {
      if (event.target !== detail || event.propertyName !== "transform") return;
      if (shell.dataset.slide === "drag") return;
      clearTimers();
      state.dismissing = false;
      delete shell.dataset.slide;
    };
    detail.addEventListener("transitionend", onEnd);
    const cleanupSwipe = swipeBack(shell, detail, {
      isOpen: () => store.detailOpen && !state.dismissing,
      canStart: () => {
        const t = store.currentTicket;
        return !t || !!store.viewOf(t) || store.paneAt(t) === 0;
      },
      onDragStart: () => {
        clearTimers();
        state.dismissing = false;
        shell.dataset.slide = "drag";
        syncScroll();
      },
      onCommit: (atEdge) => {
        clearTimers();
        if (atEdge) {
          resetSlide();
          return;
        }
        state.dismissing = true;
        shell.dataset.slide = "out";
        settleAfter(SLIDE_MS);
        state.fallback = setTimeout(() => {
          state.fallback = 0;
          if (state.dismissing && store.detailOpen) {
            store.detail(false);
            store.sync();
          }
        }, 120);
      },
      onSnap: (atOrigin) => {
        clearTimers();
        state.dismissing = false;
        if (atOrigin) {
          delete shell.dataset.slide;
          return;
        }
        shell.dataset.slide = "snap";
        settleAfter(280);
      },
      onCancel: resetSlide,
      onBack: () => store.back(),
    });
    return () => {
      detail.removeEventListener("transitionend", onEnd);
      cleanupSwipe();
      resetSlide();
    };
  }, [store, phone]);

  useLayoutEffect(() => {
    const shell = shellRef.current;
    const state = slideRef.current;
    if (!shell) return;
    const reduced = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    const boardSwitched = state.wasBoardId !== activeId;
    const wasOpen = state.wasOpen;
    state.wasBoardId = activeId;
    state.wasOpen = store.detailOpen;
    if (!phone || hidden || !board || reduced || boardSwitched) {
      clearTimeout(state.timer);
      clearTimeout(state.fallback);
      state.timer = state.fallback = 0;
      state.dismissing = false;
      delete shell.dataset.slide;
      shell.style.removeProperty("--detail-drag");
      shell.style.removeProperty("--detail-open");
      return;
    }
    if (wasOpen === store.detailOpen) return;
    clearTimeout(state.fallback);
    state.fallback = 0;
    const syncScroll = () => {
      const tickets = shell.querySelector("#tickets");
      if (!tickets) return;
      tickets.scrollTop = mode === "sent" ? tickets.scrollHeight : board.scroll[mode];
    };
    const settle = () => {
      clearTimeout(state.timer);
      state.timer = setTimeout(() => {
        state.timer = 0;
        state.dismissing = false;
        delete shell.dataset.slide;
      }, SLIDE_MS);
    };
    if (store.detailOpen) {
      state.dismissing = false;
      if (shell.dataset.slide === "out") {
        shell.dataset.slide = "in";
      } else {
        shell.dataset.slide = "from";
        syncScroll();
        void shell.offsetWidth;
        shell.dataset.slide = "in";
      }
      settle();
    } else if (state.dismissing && shell.dataset.slide === "out") {
      state.dismissing = false;
    } else {
      state.dismissing = false;
      if (shell.dataset.slide === "in" || shell.dataset.slide === "drag" || shell.dataset.slide === "snap") {
        shell.style.removeProperty("--detail-drag");
        shell.style.removeProperty("--detail-open");
        shell.dataset.slide = "out";
      } else {
        shell.dataset.slide = "from-open";
        syncScroll();
        void shell.offsetWidth;
        shell.dataset.slide = "out";
      }
      settle();
    }
  }, [store, board, activeId, mode, store.detailOpen, phone, hidden]);

  return html`<div id="shell" ref=${shellRef} hidden=${hidden} data-mode=${mode} data-detail=${String(store.detailOpen)} data-link=${store.link} data-calm=${String(store.calm)}
    data-side=${store.rail ? "rail" : "full"}>
    <${Sidebar} store=${store} bp=${bp} />
    <header id="board-header" inert=${(phone && store.detailOpen) || undefined}>
      <button id="board-menu" type="button" aria-expanded=${String(store.sheetOpen)} aria-controls="sidebar"
        onClick=${() => store.openSheet(!store.sheetOpen)}>
        <${Shin} size=${phone ? "medium" : "small"} scale=${2} light=${phone && (store.live || store.calm) ? "calm" : lightOf(store)} />
        ${phone
          ? html`<span class="board-heading">
              <span id="board-title" dir="auto">${title}</span>
              <span class="label" aria-hidden="true">Remote Control</span>
              <span class="sr-only">. Switch boards</span>
            </span>`
          : html`<span id="board-title">${title}</span>`}
        <${Icon} name="chevronDown" size=${16} cls="muted" />
      </button>
      ${bp !== "desktop" && html`<${Pill} store=${store} id="link-pill" home=${phone} />`}
    </header>
    ${!hidden && html`<${Strip} store=${store} />`}
    <div class="workspace">
      <${WorkList} store=${store} bp=${bp} />
      ${bp === "desktop" && mode === "board" && store.detailOpen && html`<button type="button" class="detail-scrim" aria-label="Close the ticket" onClick=${() => store.back()}></button>`}
      <${Detail} store=${store} bp=${bp} />
    </div>
  </div>`;
}

export function App({ store }) {
  useStore(store);
  const bp = useBreakpoint();
  useLayoutEffect(() => {
    const want = store.focus;
    if (!want) return;
    store.focus = null;
    const target =
      want === "selection"
        ? document.getElementById("selection")
        : want === "note"
          ? document.getElementById("pane-name")
        : want === "row"
          ? document.querySelector('#tickets .ticket[aria-pressed="true"]')
          : document.getElementById(
              {
                prompt: "prompt",
                pair: "pair",
                "device-name": "device-name",
                rename: "rename-title",
                "card-line": "card-line",
              }[want] || "code",
            );
    if (target?.getClientRects().length) target.focus({ preventScroll: true });
  });
  return html`
    <${Booting} store=${store} hidden=${store.screen !== "boot"} />
    <${Pairing} store=${store} phone=${bp === "phone"} hidden=${store.screen !== "pair"} />
    <${Shell} store=${store} bp=${bp} hidden=${store.screen !== "shell"} />
    <${NewTicket} store=${store} />
    <${StartSheet} store=${store} />
    <${CardSheet} store=${store} />
    <${AwaySheet} store=${store} />
    <${NoteSheet} store=${store} />
    <${ProposalSheet} store=${store} />
    <${Settings} store=${store} bp=${bp} />
    <${Toast} store=${store} />`;
}
