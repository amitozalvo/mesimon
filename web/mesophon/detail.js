// One ticket: two rows about it, then the transcript, with its notes as the
// panes beside it (T-701), and the composer. Every element keeps its place
// in the DOM even when empty, so revocation visibly clears protected content
// rather than removing it.
import { html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { Shin, animOf, isCrashed } from "./shin.js";
import { Attention, cardAnswers } from "./dialogs.js";
import { CrownMark, StartButton, StartReceipt, Tags, WorktreeMark, agoWords, crownTouch, exitWords, loggedOut, stateAge, stoppedWhen } from "./lists.js";
import { NotePane, NotesList, PictureList, PicturePick, pastePictures } from "./notepad.js";
import { draftPictures, maskedBy, receiptTick, saidByBubble, sentPrompt, strandedOf } from "./sessions.js";
import { startWaiting } from "./starts.js";
import { modeHelp, picksDelivery, queueWords, sendRefused, shellLine, waitingWords, waitsOnYou } from "./queue.js";
import { TicketHands, Chat, SentMessage, turnWords } from "./transcript.js";
import { DetailsPane, ShellNote, editScope, useTapPause } from "./compose.js";
import { letterWords, waitingLetter, trackingLetter } from "./letters.js";
import { copyText } from "./markdown.js";
import { KEYS_TEXT_MAX_BYTES, helperRecipient, hostState } from "./store.js";
import { mixTrackMark, swipeAway, swipePanes, swipeTrack } from "./swipe.js";
import { enterSends, keepAtEnd, onPhone } from "./viewport.js";
import { Pill } from "./pill.js";

// The pane's width in cells, for drawing its lines as the screen they came
// from (T-506). An older host names none: the longest line stands in, which
// is the pane's width whenever the pane laid its own lines out.
const screenCols = (entry) => {
  if (entry?.cols) return entry.cols;
  const longest = Math.max(0, ...(entry?.displayed || "").split("\n").map((line) => line.length));
  return Math.min(200, Math.max(80, longest));
};
// A line that is only a rule (Claude Code's `────` between turns, a markdown
// `---`) is drawn as one, however wide the pane was: it is the line that
// wrapped into three when the browser reflowed the pane.
const RULE = /^\s*[─━═╌╍┄┅┈┉\-_=~]{8,}\s*$/u;
const screenRows = (text) => {
  const lines = text.split("\n");
  return lines.map((line, i) =>
    RULE.test(line) ? html`<span class="screen-rule" key=${i}></span>` : i < lines.length - 1 ? `${line}\n` : line,
  );
};

export function ticketTabStops(store, ticket, panes = ticket ? store.panesOf(ticket) : []) {
  if (!ticket) return [];
  const paneCount = Math.max(0, panes.length - 1);
  const helperChosen = store.viewingHelper(ticket);
  const screen = store.screenShown(ticket);
  const stops = [];
  if (store.chatCapable) {
    stops.push({
      key: "chat",
      id: "tab-chat",
      activate: () => {
        const cur = store.currentTicket;
        if (!cur) return;
        store.showPane(cur.id, 0);
        store.setOutputView("chat");
      },
    });
  }
  if (!helperChosen && (screen || !store.chatCapable)) {
    stops.push({
      key: "terminal",
      id: "tab-terminal",
      activate: () => {
        const cur = store.currentTicket;
        if (!cur || (!store.screenShown(cur) && store.chatCapable)) return;
        store.showPane(cur.id, 0);
        store.setOutputView("raw");
      },
    });
  }
  if (paneCount > 0) {
    stops.push({
      key: "notes",
      id: "tab-notes",
      activate: () => {
        const cur = store.currentTicket;
        if (!cur) return;
        const curCount = Math.max(0, store.panesOf(cur).length - 1);
        if (curCount > 1) store.showView(cur.id, "notes");
        else if (curCount === 1) store.showPane(cur.id, 1);
      },
    });
  }
  stops.push({
    key: "details",
    id: "tab-details",
    activate: () => {
      const cur = store.currentTicket;
      if (!cur) return;
      store.showView(cur.id, "details");
    },
  });
  return stops;
}

export function currentTicketTabKey(store, ticket, at = ticket ? store.paneAt(ticket) : 0, view = store.viewOf(ticket)) {
  if (view === "details") return "details";
  if (view === "notes" || at > 0) return "notes";
  return store.chatShown ? "chat" : "terminal";
}

export function isFirstTicketTab(store, ticket) {
  if (!ticket) return true;
  const view = store.viewOf(ticket);
  const at = store.paneAt(ticket);
  if (!view && at > 0) return false;
  const stops = ticketTabStops(store, ticket);
  if (!stops.length) return true;
  return stops[0].key === currentTicketTabKey(store, ticket, at, view);
}

// The ticket page's tabs (T-1208): the conversation, the agent's own
// terminal screen, and the notes. A parked agent's conversation is still
// its file, but its screen is gone, and away the screen is the terminal's
// to show (T-698): there the Terminal tab is off.
function TicketTabs({ store, ticket, panes, at, tabsRef }) {
  const chat = store.chatShown;
  const paneCount = panes.length - 1;
  const notes = panes.reduce((n, p) => n + (p.kind === "unread" ? p.count : p.kind === "transcript" ? 0 : 1), 0);
  const screen = store.screenShown(ticket);
  // Details and the Notes list (T-1208) are views of their own over the
  // panes: the list opens a note's pane, and the tab is the way back. A
  // ticket with one note has no list to pick from: the tab opens it (T-1306).
  const view = store.viewOf(ticket);
  const details = view === "details";
  const listed = view === "notes";
  const show = (view) => {
    store.showPane(ticket.id, 0);
    store.setOutputView(view);
  };
  const tab = (id, on, label, press, off = false, count = "") => html`<button id=${id} type="button" role="tab"
    aria-selected=${String(on)} class=${on ? "on" : ""} disabled=${off} onClick=${press}>${label}${count !== "" && html`<span class="tab-count">${count}</span>`}</button>`;
  // Hands waiting in the conversation while it is not what you see (T-1598).
  const onChat = !view && at === 0 && chat;
  const waiting = onChat ? 0 : store.handStops.filter((h) => !h.closed_by).length;
  const helperChosen = store.viewingHelper(ticket);
  return html`<nav id="ticket-tabs" class="ticket-tabs" role="tablist" aria-label="Ticket" ref=${tabsRef}>
    <span class="ticket-tab-mark" aria-hidden="true"></span>
    ${store.chatCapable && html`<button id="tab-chat" type="button" role="tab" aria-selected=${String(onChat)} class=${onChat ? "on" : ""}
      onClick=${() => show("chat")}>Chat${waiting > 0 && html`<span class="tab-count tab-count-hand" aria-label=${`${waiting} ${waiting === 1 ? "hand" : "hands"} waiting`}><${Icon} name="hand" size=${12} width=${2.4} />${waiting}</span>`}</button>`}
    ${!helperChosen && tab("tab-terminal", !view && at === 0 && !chat, "Terminal", () => show("raw"), !screen && store.chatCapable)}
    ${tab("tab-notes", listed || (!view && at > 0), "Notes", () => (paneCount > 1 ? store.showView(ticket.id, "notes") : paneCount ? store.showPane(ticket.id, 1) : store.editNote(ticket.id)),
      !notes && !store.canWriteNotes, notes || "")}
    ${tab("tab-details", details, "Details", () => store.showView(ticket.id, "details"))}
  </nav>`;
}

// Scrollable row of agent names under the tabs on multi-agent tickets (T-2108):
// main agent first, then seated helpers (with tier and crown badge), then ended
// or gone helpers marked with `x` (never `||`). Single-agent tickets draw none.
function switcherMark(agent, live) {
  if (agent.gone || agent.state === "exited" || agent.state === "failed")
    return html`<span class="agent-pill-mark agent-mark-ended" aria-hidden="true">x</span>`;
  if (agent.state === "needs attention")
    return html`<span class="agent-pill-mark agent-mark-attn" aria-hidden="true">!</span>`;
  if (["starting", "working", "stopping"].includes(agent.state))
    return html`<span class="agent-pill-mark agent-mark-work" aria-hidden="true">${live ? html`<${Icon} name="spinner" size=${12} width=${2.3} cls="spin" />` : "*"}</span>`;
  if (agent.state === "sleeping")
    return html`<span class="agent-pill-mark agent-mark-asleep" aria-hidden="true">z</span>`;
  return html`<span class="agent-pill-mark agent-mark-idle" aria-hidden="true">✓</span>`;
}

function AgentSwitcher({ store, ticket }) {
  const items = store.switcherAgents(ticket);
  const strip = useRef();
  const active = store.activeAgent(ticket);
  const viewingHelper = store.viewingHelper(ticket);
  const live = (store.hostLive(ticket) || (store.calm && store.hostSteady(ticket))) && !store.board.cached;
  useLayoutEffect(() => {
    const node = strip.current;
    const pill = node?.querySelector('[aria-selected="true"]');
    if (!node || !pill) return;
    const left = pill.getBoundingClientRect().left - node.getBoundingClientRect().left + node.scrollLeft;
    const pad = 12;
    if (left - pad < node.scrollLeft) node.scrollLeft = Math.max(0, left - pad);
    else if (left + pill.offsetWidth + pad > node.scrollLeft + node.clientWidth)
      node.scrollLeft = left + pill.offsetWidth + pad - node.clientWidth;
  }, [ticket?.id, active?.session, viewingHelper, items.length]);
  if (!items.length) return null;
  return html`<div id="agent-switcher" class="agent-switcher" role="tablist" aria-label="Agents" ref=${strip}>
    ${items.map(({ main, session, agent }) => {
      const on = main ? !viewingHelper : viewingHelper && active?.session === session;
      const ended = agent.gone || agent.state === "exited" || agent.state === "failed";
      const name = main ? agent.provider : agent.name;
      const tier = !main && agent.tier ? agent.tier : "";
      const crown = !main && !!agent.crown_started;
      const label = [
        name,
        tier,
        crown && "started by the crown",
        agent.gone ? "gone" : isCrashed(agent) ? "crashed" : agent.state === "exited" ? "ended" : agent.state,
      ].filter(Boolean).join(" · ");
      return html`<button type="button" role="tab" key=${main ? `main:${session || "seat"}` : session}
        data-session=${session} data-agent-role=${main ? "main" : agent.name}
        aria-selected=${String(on)} aria-label=${label}
        class=${`agent-pill${on ? " on" : ""}${ended ? " agent-pill-ended" : ""}`}
        onClick=${() => store.selectAgent(ticket.id, session, main)}>
        ${switcherMark(agent, live)}
        <span class="agent-pill-name" dir="auto">${name}</span>
        ${tier && html`<span class="agent-pill-tier" dir="auto">${tier}</span>`}
        ${crown && html`<span class="agent-pill-crown" title="Started by the crown" aria-hidden="true"><${Icon} name="crown" size=${12} width=${2.2} /></span>`}
      </button>`;
    })}
    ${ticket.helpers_omitted > 0 && html`<span class="agent-switcher-omitted" role="note">+${ticket.helpers_omitted} on terminal</span>`}
  </div>`;
}

// The keys a phone has no key for (T-1208), sent straight into the
// agent's pane: the desk's own keys at its prompt and its dialogs. Enter is
// the line's own ⏎ (T-1219), which sends Enter alone when the line is
// empty, so the other fourteen fit two rows of a 360 px phone, none under
// 44 px and none behind a sideways scroll.
const KEYS = [
  ["escape", "esc"], ["tab", "tab"], ["ctrl_c", "^C"], ["up", "↑"], ["down", "↓"],
  ["left", "←"], ["right", "→"], ["ctrl_r", "^R"], ["ctrl_d", "^D"], ["backspace", "⌫"],
];
const DIGITS = ["1", "2", "3", "4"];

// The Terminal tab's keyboard (T-1208): a bar of keys, and a line typed
// into the pane, Enter after it, or each key as it is typed.
// The typed line belongs to its conversation (T-1219), kept on the session's
// entry as the composer's draft is: another ticket's or another session's
// Terminal tab never shows it, so it never goes to that agent, and it is
// there again on coming back. The page holds it in memory only.
function KeyBar({ store, ticket }) {
  const entry = store.entry;
  // A dialog the page answers on a card is answered there (T-1208): the
  // terminal refuses keys at it, so the bar rests until it is gone. At any
  // other stop the keys go in and answer the agent's own dialog (T-1218).
  const card = cardAnswers(store, ticket.agent);
  const asks = !card && ticket.agent?.state === "needs attention";
  const live = store.keysReach(ticket) && !card;
  // A typed line and its Enter on their way: no second line, no Enter.
  const typing = store.typing;
  const send = (press) => store.sendKeys(press);
  return html`<footer class="keys-area" data-acts-on=${JSON.stringify(["keys", ticket.id, ticket.agent?.session])} aria-label="Keys">
    ${asks && live && html`<p id="keys-asks" class="stopped-why">These keys answer what the agent’s terminal is asking.</p>`}
    <div class="key-bar" role="group" aria-label="Keys for the agent's terminal">
      ${KEYS.map(([key, label]) => html`<button type="button" class="key" key=${key} data-key=${key} data-press=${"key:" + key} disabled=${!live}
        aria-label=${key.replace("_", " ")} onClick=${() => send({ key })}>${label}</button>`)}
      ${DIGITS.map((d) => html`<button type="button" class="key" key=${d} data-text=${d} data-press=${"digit:" + d} disabled=${!live}
        onClick=${() => send({ text: d })}>${d}</button>`)}
    </div>
    <form id="keys-form" class="keys-line" onSubmit=${(e) => {
      e.preventDefault();
      if (typing || !entry) return;
      // A line goes, then its Enter once the host has it; alone, Enter.
      // A refused line keeps the field and sends no Enter, and the field
      // clears only if it still holds the line that went (T-1218): its own
      // conversation's, wherever the page is by then.
      const text = entry.keysLine || "";
      if (text)
        store.typeLine(text, (sent) => {
          if (entry.keysLine !== sent) return;
          entry.keysLine = "";
          store.emit();
        });
      else send({ key: "enter" });
    }}>
      <span class=${`keys-prompt${asks && live ? " keys-prompt-attn" : ""}`} aria-hidden="true">›</span>
      <input id="keys-text" class="keys-text" key=${entry?.key} value=${entry?.keysLine || ""} type="text" autocomplete="off" autocapitalize="off" spellcheck="false"
        enterkeyhint="send" disabled=${!live} aria-label="Type into the agent's terminal" maxlength=${KEYS_TEXT_MAX_BYTES}
        onInput=${(e) => {
          if (!entry) return;
          const hadText = !!entry.keysLine;
          entry.keysLine = e.currentTarget.value;
          if (!!entry.keysLine !== hadText) store.emit();
        }}
        placeholder=${live || (store.steady || onPhone() && store.outSaid) && !card ? "Type a line, then ⏎" : card ? "The agent waits on you: answer it above" : store.noSignal ? "Needs a connection" : "The agent's terminal is out of reach"} />
      <button id="keys-send" data-press=${entry?.keysLine ? "line" : "enter"} type="submit" class="send" disabled=${!live || typing} aria-label="Send the line and Enter, or Enter alone"><${Icon} name="enter" size=${18} width=${2.2} /></button>
    </form>
  </footer>`;
}

// An agent whose process ended (T-1208): why and when, and the two ways on.
// With words or pictures in the field, Resume takes the field's own road
// (T-1219), pictures uploaded first and the sending guards with it; it once
// sent the words with a picture's mark and no picture. With none, it
// resumes at once.
function StoppedLine({ store, ticket }) {
  const agent = ticket.agent;
  const entry = store.entry;
  const waiting = startWaiting(store.startOf(ticket));
  return html`<div id="stopped-line" data-acts-on=${JSON.stringify(["stopped", ticket.id, agent.session])} class="agent-line stopped-line" role="group" aria-label="Agent stopped">
    <p><span class="mark mark-stopped" aria-hidden="true"></span><b>${stoppedWhen(store.board, agent)}</b></p>
    <p class="stopped-why">${loggedOut(agent)
      ? `${agent.provider} was logged out. Log in to ${agent.provider} at your terminal first; then Resume picks its conversation up where it stopped, with what you type below if anything.`
      : `${agent.provider}’s process ended. Its conversation is kept: Resume picks it up where it stopped, with what you type below if anything.`}</p>
    <div class="stopped-actions">
      <button id="resume-agent" data-press="resume" type="button" class=${loggedOut(agent) ? "btn" : "btn btn-pri"}
        disabled=${!store.canResume || waiting || !!entry?.sending || !!maskedBy(entry) || entry?.reading > 0}
        onClick=${() => (entry?.draft.trim() ? store.submitPrompt(undefined, { resume: true }) : store.resumeAgent(ticket.id, "", entry?.tier || ""))}><${Icon} name="play" size=${15} /><span>Resume</span></button>
      <button id="fresh-agent" data-press="fresh" type="button" class="btn" disabled=${!store.canStart || waiting}
        onClick=${() => store.openStart(ticket.id)}>Start fresh</button>
    </div>
    ${!store.steady && !(onPhone() && store.outSaid) && html`<p class="stopped-why">Resuming needs ${store.noSignal ? "a connection" : "your terminal back"}.</p>`}
  </div>`;
}

function Output({ store, ticket, entry, live, agentRow, chatMode }) {
  const chat = chatMode ?? store.chatShown;
  const ref = useRef();
  const shown = useRef();
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node || !node.getClientRects().length) return;
    const key = entry?.key;
    if (shown.current !== key || store.outputKey !== key) {
      shown.current = store.outputKey = key;
      node.scrollTop = entry?.following ? node.scrollHeight : entry?.scroll || 0;
    } else if (entry?.following) node.scrollTop = node.scrollHeight;
  });
  useLayoutEffect(() => keepAtEnd(ref.current, () => !!entry?.following));
  const active = ticket ? store.activeAgent(ticket) : undefined;
  const text =
    entry?.displayed ||
    (entry?.receivedAt
      ? "No output in the latest preview."
      : active
        ? "Waiting for the first preview…"
        : ticket
          ? "No agent output."
          : "");
  const following = chat ? entry?.chatFollowing !== false : entry?.following;
  const unread = chat ? entry?.chatUnread : entry?.unread;
  // The dialog waiting on you is the conversation's last row (T-701): the
  // permission, the question or the plan sits where the agent stopped. On
  // the screen it sits above the lines.
  const attention = html`<${Attention} store=${store} ticket=${ticket} agent=${active} helper=${store.viewingHelper(ticket)} entry=${entry} live=${live} />`;
  // The screen (T-506): the lines at the pane's own width, the type sized by
  // CSS so that width fills the panel, and a line the capture joined wrapped
  // back where the pane had it. Where the pane is wider than the panel can
  // show legibly, the lines reflow at the panel's width and the rules stay
  // one row each (`.screen-lines`).
  return html`<section class="output" aria-label="Output" hidden=${!active || (active.state === "sleeping" && !chat)}>
    ${!chat && attention}
    <div class="output-body">
      ${chat
        ? html`<${Chat} store=${store} entry=${entry} agent=${active} tail=${attention} agentRow=${agentRow} />`
        : html`<pre id="preview" ref=${ref} class="screen" style=${{ "--cols": screenCols(entry) }} aria-label="Agent output" tabindex="0"
        onKeyDown=${(e) => {
          if (e.key !== "Enter" || e.repeat || e.isComposing || e.shiftKey || e.altKey || e.ctrlKey || e.metaKey) return;
          if (store.typing || cardAnswers(store, ticket.agent) || !store.keysReach(ticket)) return;
          e.preventDefault();
          store.sendKeys({ key: "enter" });
        }}
        onScroll=${(e) => store.outputScrolled(e.currentTarget)}><span class="screen-lines">${screenRows(text)}</span></pre>`}
      <button id="latest" type="button" class="latest" hidden=${!entry || following}
        onClick=${() => store.latest()}><${Icon} name="down" size=${16} /><span>${unread ? `New ${chat ? "words" : "preview"} · Jump to latest` : "Jump to latest"}</span></button>
    </div>
  </section>`;
}

// What the field says over an empty or a parked seat (T-709), before any
// words: the press starts or wakes, and why it cannot when it cannot.
function startPlaceholder(store, ticket, asleep) {
  const who = asleep ? ticket.agent.provider : "an agent";
  if (!store.steady) {
    const verb = asleep ? "wake" : "start";
    return store.noSignal ? `Needs a connection to ${verb} ${who}` : `Needs your terminal connected to ${verb} ${who}`;
  }
  if (startWaiting(store.startOf(ticket))) return `${asleep ? "Waking" : "Starting"} ${who}…`;
  return asleep ? `Wake ${who} with these words…` : "Start an agent with these words…";
}

async function copyWords(store, text) {
  store.say((await copyText(text)) ? "Copied" : "Could not copy");
  store.emit();
}

// The helper the field writes to, always by name (T-2109). A sleeping one's
// field is off while nothing can wake it, and says what it waits for.
function helperPlaceholder(store, ticket, helper, starts, who) {
  if (helper?.gone) return `To ${who} (gone)`;
  if (starts && !store.steady)
    return store.noSignal ? `Needs a connection to wake ${who}` : `Needs your terminal connected to wake ${who}`;
  return helper?.state === "stopping" ? `${who} is stopping · words wait here…` : `To ${who}`;
}

// What the press says it does there: the field's words when it has any,
// and a plain start, wake or resume when it has none (T-1208).
function startLabel(store, ticket, asleep, stopped, words) {
  if (stopped && store.resumes) return words ? "Resume agent with these words" : "Resume agent";
  if (asleep) return words ? "Wake agent with these words" : "Wake agent";
  return words ? "Start agent with these words" : "Start agent on the ticket’s title";
}

// The hands on the mascot's own line (T-2141; T-1598's bar over the field is
// gone: nothing stands between this line and the input). Several say which
// one is selected and the steps to older and newer, which stop at either end.
// The needs-you pill is the press that shows the hand (T-2152): it holds the
// hand's words while the agent only waits on them. A turn's words, a dialog's
// "Waiting for you" and a crashed, ended or gone agent's keep the line, and
// the pill beside them says a hand is up. Shown one of several, a turn's or a
// dialog's line names it until the reader scrolls on.
// Lower itself is only ever the hand's own button, where its words are whole.
function HandWalk({ store, stops, words, asks, dialog, turn }) {
  const at = store.handIndex;
  const stop = stops[at];
  const many = stops.length > 1;
  const named = asks || (many && (turn || dialog) && store.entry?.handTarget === stop.id);
  const said = named ? stop.reason : words;
  const show = `Show hand ${at + 1} of ${stops.length}: ${stop.reason}`;
  // A step that reaches its end hands the focus to the other one, once the
  // page has drawn it on (it may have been off until this step).
  const handoff = useRef();
  useLayoutEffect(() => {
    if (!handoff.current) return;
    document.getElementById(handoff.current)?.focus({ preventScroll: true });
    handoff.current = undefined;
  });
  const step = (by, other) => {
    const end = by < 0 ? at + by <= 0 : at + by >= stops.length - 1;
    if (end) handoff.current = other;
    store.stepHand(by);
  };
  const line = html`<span key=${said} class=${turn && !named ? "agent-activity agent-activity-live" : "agent-activity"} dir="auto">${said}</span>`;
  return html`<button id="hand-walk-main" type="button" class="hand-walk-main" aria-label=${named ? show : `${words}. ${show}`}
      onClick=${() => store.showHand(stop.id, "main")}>
      ${!named && line}
      <span class=${`hand-walk-pill${named ? " hand-walk-named" : ""}`}>
        <span class="hand-walk-mark" aria-hidden="true"><${Icon} name="hand" size=${15} width=${2.2} /></span>
        ${many && html`<span class="hand-walk-count">${at + 1} of ${stops.length}</span>`}
        ${named ? line : !many && html`<span>Raised hand</span>`}
        ${!many && html`<span class="hand-walk-go" aria-hidden="true"><${Icon} name="chevronRight" size=${15} width=${2.2} /></span>`}
      </span>
    </button>
    ${many && html`<button id="hand-older" type="button" class="hand-walk-step" aria-label="Older hand" disabled=${at === 0}
        onClick=${() => step(-1, "hand-newer")}><${Icon} name="chevronUp" size=${16} width=${2.2} /></button>
      <button id="hand-newer" type="button" class="hand-walk-step" aria-label="Newer hand" disabled=${at === stops.length - 1}
        onClick=${() => step(1, "hand-older")}><${Icon} name="chevronDown" size=${16} width=${2.2} /></button>`}`;
}

// The steps folded while the keyboard is up (T-1598): one press shows the
// selected hand, each next one the one before it, round to the newest. It
// never takes the focus, so the field keeps it and the keyboard stays.
function HandChip({ store }) {
  const touched = useRef(false);
  const stops = store.handStops;
  const at = store.handIndex;
  const shown = store.entry?.handTarget === stops[at].id;
  const next = shown ? (at === 0 ? stops.length - 1 : at - 1) : at;
  return html`<button id="hand-chip" type="button" class=${`hand-chip${stops[at].closed_by ? " hand-chip-quiet" : ""}`}
      aria-label=${`Show ${shown ? "the next hand, " : "hand "}${next + 1} of ${stops.length}: ${stops[next].reason}`}
      onPointerDown=${(e) => e.preventDefault()} onMouseDown=${(e) => e.preventDefault()}
      onPointerUp=${(e) => {
        // A touch acts on its release: WebKit sends no click after a
        // pointerdown held back, and one that does come is the same press.
        if (e.pointerType === "mouse") return;
        touched.current = true;
        setTimeout(() => { touched.current = false; }, 600);
        store.walkHand();
      }}
      onClick=${() => {
        if (touched.current) touched.current = false;
        else store.walkHand();
      }}><span class="hand-chip-pill"><${Icon} name="hand" size=${14} width=${2.2} />${stops.length > 1 && html`<span>${at + 1}/${stops.length}</span>`}</span></button>`;
}

// What needs you elsewhere (T-1598), beside a list: a phone counts it on
// Back instead (T-2141), whose press is the way to it. A mark in the header while
// another ticket waits on you, or, from an older host, another session's
// hand on this one; a press lists them, and a row opens its ticket.
function NeedsMark({ store }) {
  const rows = store.needsElsewhere;
  if (!rows.length) return null;
  const n = rows.length;
  return html`<button id="needs-mark" type="button" class="needs-mark" aria-haspopup="dialog" aria-expanded=${String(!!store.needsOpen)}
    aria-label=${`${n} more ${n === 1 ? "needs" : "need"} you`} onClick=${() => store.openNeeds(!store.needsOpen)}><span class="needs-mark-pill">!${n}</span></button>`;
}
function NeedsSheet({ store }) {
  const rows = store.needsElsewhere;
  const ref = useRef();
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    node.querySelector("button")?.focus({ preventScroll: true });
    return swipeAway(node, () => store.openNeeds(false));
  }, [!!store.needsOpen && rows.length > 0]);
  if (!store.needsOpen || !rows.length) return null;
  return html`<div id="needs-sheet" class="needs-sheet" role="dialog" aria-label="Needs you elsewhere" ref=${ref}>
    <p class="needs-sheet-title">Needs you elsewhere</p>
    ${rows.map((row) => row.here
      ? html`<p key="here" class="needs-row needs-row-here"><span class="needs-row-name"><b>This ticket</b> · another session</span>
          <span class="needs-row-why"><span class="needs-why">✋ ${row.count}</span> · your terminal shows it</span></p>`
      : html`<button key=${row.ticket.id} type="button" class="needs-row" onClick=${() => {
          const helper = row.ticket.agent?.state === "needs attention"
            ? undefined
            : row.ticket.helpers?.find((h) => h.state === "needs attention");
          store.select(row.ticket.id, helper ? { session: helper.session } : undefined);
        }}>
          <span class="needs-row-name" dir="auto"><b>${row.ticket.key}</b> · ${row.ticket.title}</span>
          <span class="needs-row-why needs-why" dir="auto">${row.why}</span></button>`)}
    <button id="needs-close" type="button" class="btn btn-quiet needs-close" onClick=${() => store.openNeeds(false)}>Close</button>
  </div>`;
}

function lastSeenState(agent, waiting) {
  if (waiting) return "waiting for you";
  if (isCrashed(agent)) return "crashed";
  if (agent?.state === "exited") return "ended";
  if (agent?.state === "stopping") return "stopping";
  return (agent?.state || "idle").toLowerCase();
}

function paneShownFor(store, boardId, ticket, chatMode, onTranscriptPane) {
  if (!ticket) return false;
  if (chatMode === undefined) return store.paneOnScreen(boardId, ticket.id);
  return !!onTranscriptPane && !!store.detailOpen && boardId === store.active?.pin.board && store.board?.current?.id === ticket.id;
}

function chatOnScreenFor(store, ticket, entry, active, chatMode, onTranscriptPane) {
  if (!ticket) return false;
  if (chatMode === undefined) return store.chatOnScreen(entry?.board, ticket.id);
  return (
    paneShownFor(store, entry?.board ?? store.active?.pin.board, ticket, chatMode, onTranscriptPane) &&
    !!active &&
    !!chatMode &&
    (active.state !== "sleeping" || !!entry?.chat)
  );
}

function handBarShownFor(store, ticket, entry, active, chatMode, onTranscriptPane) {
  if (!ticket) return false;
  if (chatMode === undefined) return store.handBarShown(ticket);
  if (!store.handStops.length) return false;
  return store.currentHands(ticket)
    ? paneShownFor(store, store.active?.pin.board, ticket, chatMode, onTranscriptPane) && (!!chatMode || !active)
    : chatOnScreenFor(store, ticket, entry, active, chatMode, onTranscriptPane);
}

// Chat's one thin line above the field (T-1996, T-2108): the mascot and its
// label, with no bar between this line and the input. Away draws a translucent
// mascot with `Last seen <state>`; crashed draws `X` eyes with `Crashed`;
// closed by a person draws the normal face with `Ended`. Its hands are walked
// from here (T-2141), with no agent on the ticket too.
function AgentRow({ store, ticket, entry, running, hands }) {
  const agent = store.activeAgent(ticket);
  const stops = (hands ?? store.handBarShown(ticket)) ? store.handStops : [];
  if (!agent && !stops.length) return null;
  const { state, doing } = agent || {};
  const isHelper = store.viewingHelper(ticket);
  const live = !agent || ((store.hostLive(ticket) || (store.calm && store.hostSteady(ticket))) && !store.board.cached);
  // A hand can stay open while the agent carries on. The running turn
  // keeps its words, and the line's press still takes you to the question.
  // A helper waits on its own hands, not on another session's.
  const waiting = !agent || !running && (waitsOnYou(agent) ||
    (state === "idle" && store.handStops.some(h => !h.closed_by && (!isHelper || h.session === agent.session))));
  const anim = waiting ? "needs" : state === "working" && doing === "thinking" ? "thinking" : animOf(agent);
  const turn = live && !waiting && state === "working";
  // The same reading as the live line's (T-1996), made on every draw so the
  // turn's start is marked even while the bar says something else.
  const said = agent && turnWords(store, entry, agent);
  const now = turn ? said : null;
  // A sleeping helper's wake (T-2109): waiting its turn, or on its way.
  const waking = isHelper && state === "sleeping" && (store.wakeWaits(ticket) ? "Waiting to wake" : startWaiting(store.seatStart(ticket)) && "Waking…");
  const replaced = agent?.gone && ticket.helpers?.some((h) => h.name === agent.name && h.tier === agent.tier && h.state !== "exited");
  const words = !live
    ? `Last seen ${lastSeenState(agent, waiting)}`
    : agent?.gone
      ? replaced ? "Gone · another has its place" : "Gone"
      : waking
      ? waking
      : waiting
        ? "Waiting for you"
        : state === "working"
          ? (now?.words ?? (anim === "thinking" ? "Thinking…" : doing))
          : isCrashed(agent)
            ? "Crashed"
            : state === "exited"
              ? "Ended"
              : state === "stopping"
                ? "Stopping…"
                : state
                  ? state.charAt(0).toUpperCase() + state.slice(1)
                  : "";
  // The hand's own words take the line when it is what the agent waits on. A
  // permission, a question or a plan is another thing to answer (T-2152), and
  // so is another session's one hand on an idle helper's line.
  const dialog = live && waitsOnYou(agent);
  const asks = live && !dialog && !agent?.gone && !waking && (waiting || (state === "idle" && stops.length > 1));
  const shin = html`<${Shin} scale=${2} anim=${live ? anim : "stale"} />`;
  if (stops.length)
    return html`<div id="hand-walk" class="agent-row hand-walk" role="group" aria-label=${`Raised hands · ${stops.length} waiting on you`}>
      ${shin}
      <${HandWalk} store=${store} stops=${stops} words=${words} asks=${asks} dialog=${dialog} turn=${turn} />
    </div>`;
  return html`<div class="agent-row">
    ${shin}
    <span key=${words} class=${turn ? "agent-activity agent-activity-live" : "agent-activity"} dir="auto">${words}</span>
  </div>`;
}

function Composer({ store, ticket, entry, live, agentRow, chatMode, onTranscriptPane = true }) {
  const isHelper = store.viewingHelper(ticket);
  const active = ticket ? store.activeAgent(ticket) : undefined;
  const hasSwitcher = ticket ? store.switcherAgents(ticket).length > 0 : false;
  // A parked agent has no pane to type at: the field is its wake (T-709).
  // A helper's too (T-2109), where its computer takes words for helpers;
  // `shut` says why this one takes none.
  const shut = isHelper ? store.helperShut(ticket) : "";
  const asleep = !shut && active?.state === "sleeping";
  // A stopped agent (T-1208) has no pane either: the field resumes it.
  const stopped = store.stopped(ticket);
  const agent = shut || asleep || stopped ? undefined : active;
  // The desk's Shift+Enter on an empty or a parked seat (T-709): the same
  // field, and the press starts or wakes the agent on the words. A host
  // that starts no agents from here keeps the field off, as before.
  const starts = store.composerStarts(ticket);
  const startOff = !store.canComposeStart;
  // The terminal is away (T-881): the words are sealed for the relay and
  // queue when it is back. One waits per ticket.
  // Pressed while the connection is remade, Send waits for it (T-2087).
  const holds = !starts && !entry?.pictures.length && store.holdsSend(ticket);
  const mails = !starts && !holds && store.mailsPrompt(ticket);
  // On a phone the chip says the outage and the bubble says it waits, so the
  // box says nothing of its own (T-2122). One computer asleep under a live
  // board is not the chip's to say.
  const phoneWaits = mails && !store.live && onPhone();
  const kept = store.letterOf(ticket);
  const queueSeat = store.seatOf(ticket);
  const letter = kept?.status === "queued" && !kept.unconfirmed && queueSeat?.queued === kept.text ? undefined : kept;
  // The queued row is the person's own words, or words held for their
  // send that someone else wrote: those say who, never the words (T-1872).
  const queuedRow = queueSeat?.queued != null || queueSeat?.queue != null;
  const othersHeld = queueSeat?.queued == null && queueSeat?.queue != null;
  const waiting = queueSeat?.waiting || [];
  // At a dialog a steer would be its answer (T-568): Steer is off, and the
  // words queue, until the agent no longer waits on you. A tier switch
  // (T-643) restarts the agent at its turn's end, so its words queue too.
  const tiers = !isHelper && (agent || starts) ? store.tierChoices(ticket) : [];
  const pick = store.promptTier(ticket);
  const switching = !isHelper && !!agent && store.switchesTier(ticket);
  const steerOff = (waitsOnYou(agent) && !agent?.pane_review) || switching;
  // A Codex agent still stopping (T-1218) takes no words yet (T-1219): the
  // field keeps them, and says why Send waits.
  const stopping = agent?.state === "stopping";
  // At rest there is no choice (T-2137): none is drawn, and a Queue picked
  // over the last turn is not what this press does.
  const picks = picksDelivery(agent);
  const mode = steerOff ? "queue" : (picks && entry?.mode) || "steer";
  const sending = !!entry?.sending;
  // A picture still being read is not in the words yet (T-1219): Send waits
  // for it, as the New ticket sheet and a note's Save do, or the words would
  // go without it.
  const reading = entry?.reading > 0;
  // Over an empty, a parked or a stopped seat the press works with no words
  // too (T-1208, the person's decision): a blank start is the ticket's own
  // title and description, a blank wake or resume a plain one.
  const mask = maskedBy(entry);
  const draft = mask ? "" : entry?.draft || "";
  const shownPictures = draftPictures(entry);
  const waitStatus = !starts ? store.attachmentWaitStatus(ticket, shownPictures) : "";
  const sendOff = !!mask || !!entry?.held || sending || reading || !!kept || !!entry?.review || (starts
    ? startOff
    : mails
      ? !entry?.draft.trim()
      : !(live || holds) || !agent?.promptable || !!entry?.review || !!entry?.receipt?.waiting ||
        !!entry?.answer?.waiting || !entry?.draft.trim());
  const fieldOff = sending || (starts ? startOff : !agent);
  // An empty field trades Send for Stop while a turn runs, on every layout
  // (T-1996: the phone's Stop left its bar). Stop is keyed by session:
  // guardPresses rejects a release on the replacement node, and a Stop just
  // shown in Send's place waits until it has sat still. The field as shown
  // decides: words in flight leave it empty while their backing draft is
  // kept for a refusal to restore, and Stop is there meanwhile.
  const running = ["working", "starting"].includes((shut ? active : agent)?.state);
  const stops = !isHelper && running && !draft.trim() && store.keysReach(ticket);
  // A picture with the words (T-853): offered wherever the words can go,
  // to a host that keeps it with the ticket.
  const pictures = !!entry && !fieldOff && store.offersAskPictures;
  const caret = useRef();
  if (mask) caret.current = 0;
  const mark = (e) => {
    caret.current = e.currentTarget.selectionStart;
  };
  // The plus (T-1208) opens what can go with the words: a photo taken now,
  // pictures from the library, another ticket's key or one of this ticket's
  // notes by name. A key or a name is typed into the words where the
  // cursor was; the agent reads the rest from the board.
  const [attach, setAttach] = useState("");
  // A pick from the menu, a picture or a file, closes it (T-1476).
  const closeAttach = () => setAttach("");
  // So does a press anywhere outside the menu and its plus.
  useLayoutEffect(() => {
    if (!attach) return;
    const away = (e) => {
      if (!e.target.closest?.("#attach-menu, #attach")) setAttach("");
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [!!attach]);
  const others = attach === "ticket" ? (store.board?.found() || []).filter((t) => t.id !== ticket?.id).slice(0, 6) : [];
  const named = ticket && attach ? store.panesOf(ticket).filter((p) => p.kind === "note") : [];
  const put = (words) => {
    const at = Math.min(caret.current ?? draft.length, draft.length);
    const lead = at > 0 && !/\s$/.test(draft.slice(0, at)) ? " " : "";
    store.setDraft(`${draft.slice(0, at)}${lead}${words} ${draft.slice(at)}`);
    caret.current = at + lead.length + words.length + 1;
    setAttach("");
    store.focus = "prompt";
    store.emit();
  };
  const attaches = !!entry && !fieldOff && (pictures || !!agent || starts);
  const refused = !!entry?.delivery && entry.delivery === entry.refused;
  const tick = refused ? null : receiptTick(entry?.latest?.status);
  const chatShown = chatMode ?? store.chatShown;
  const paneShown = paneShownFor(store, entry?.board, ticket, chatMode, onTranscriptPane);
  // In the conversation a sent prompt is its ghost, then its own row
  // (T-626): no line says it was submitted. Nothing reads under the field
  // there (T-1312): a picture going up is a ring on its thumbnail, and the
  // rest is said in the conversation (`store.tell`).
  const ghost = !refused && chatShown && !!sentPrompt(entry) && entry.latest === entry.receipt;
  const chat = chatOnScreenFor(store, ticket, entry, active, chatMode, onTranscriptPane);
  // The field over its bar (T-1208): the picture, the delivery and the tier
  // as small pills, the arrow at the bar's end. Why Steer is off is the
  // Steer option's own words, and a tier switch's the tier's (T-1312).
  // Words that begin with `!` run as a shell command (T-1284).
  const shell = shellLine(draft);
  // Output renders Chat even on a sleeping seat without a cached page.
  const drawsChat = active && chatShown && paneShown;
  const passive = entry?.held || (mask && (entry.uploadingPrompt || entry.inheritedFrom || !drawsChat));
  // The field grows to its words (`field-sizing: content`); an engine
  // without it is measured by hand.
  const field = useRef();
  useLayoutEffect(() => {
    const node = field.current;
    if (!node || CSS.supports("field-sizing", "content")) return;
    node.style.height = "";
    node.style.height = `${node.scrollHeight}px`;
  }, [draft]);
  const hands = handBarShownFor(store, ticket, entry, active, chatMode, onTranscriptPane);
  const recipient = isHelper ? helperRecipient(active) : "";
  // Words for a helper that takes none now stay under its name (T-2109): to
  // read and copy, never sent to another.
  const keptWords = !!shut && !!draft.trim();
  // The conversation draws them where they stood (T-2143). Where there is
  // none on the page they stand over the mascot's line, as a waiting one does.
  const stranded = active && chatShown ? [] : strandedOf(entry);
  const messagePlaceholder = hasSwitcher && agent ? `To ${agent.provider}…` : agent ? `Message ${agent.provider}…` : "";
  return html`<footer class="composer-area" data-session=${active?.session} data-acts-on=${ticket ? JSON.stringify(["composer", ticket.id, isHelper ? active?.session : undefined]) : undefined}>
    <p id="hand-said" class="sr-only" aria-live="polite">${hands ? store.handSaid || "" : ""}</p>
    ${passive && html`<section id="sending-row" class="bubble-row" aria-label="Sending prompt">
      <div class="bubble">
        <pre id="sending-text" dir="auto">${(entry.held || mask).text}</pre>
        <p class="bubble-meta">Sending… <${Tick} state="clock" /></p>
      </div>
    </section>`}
    ${stranded.length > 0 && html`<section id="unsent-row" class="bubble-row" aria-label="Messages not sent or not confirmed">
      ${stranded.map((m) => html`<${SentMessage} key=${`${m.incarnation}:${m.id}`} store=${store} entry=${entry} message=${m} />`)}
    </section>`}
    <section id="letter-row" class="bubble-row" aria-label="Message waiting for your terminal" data-status=${letter?.status} hidden=${!letter}>
      <div class="bubble">
        <pre id="letter-text" dir="auto">${letter?.text || ""}</pre>
      </div>
      <div class="message-line" data-acts-on=${letter ? JSON.stringify(["letter", letter.id, letter.status]) : undefined}>
        <span class="message-state">${letter && waitingLetter(letter) && !onPhone() && html`<${Icon} name="moon" size=${13} />`}<span id="letter-meta">${!letter ? "" : waitingLetter(letter) && onPhone() ? "Waiting to send" : letterWords(letter)}</span>${letter && !onPhone()
          && html`<${Tick} state=${letter.status === "local" ? "clock" : letter.status === "relay" ? "one" : ""} />`}</span>
        ${letter && !waitingLetter(letter) && !trackingLetter(letter) && html`<button id="letter-copy" type="button" class="message-act" onClick=${() => copyWords(store, letter.text)}>Copy</button>`}
        <button id="letter-back" type="button" class="message-act" hidden=${trackingLetter(letter)} onClick=${() => store.retractPrompt(letter.id)}>${waitingLetter(letter) ? "Take back" : "Discard"}</button>
      </div>
    </section>
    <section id="waiting-row" class="bubble-row" aria-label="Queued by others" hidden=${!waiting.length}>
      ${waiting.map((w) => html`<p class="bubble-meta waiting-line"><${Icon} name="hourglass" size=${13} /><span>${waitingWords(w)}</span></p>`)}
    </section>
    <section id="queued-row" data-acts-on=${JSON.stringify(["queue", ticket?.id, queueSeat?.queue?.entry])} class="bubble-row" aria-label="Queued prompt" hidden=${!queuedRow}>
      <div class="bubble" hidden=${othersHeld || !queueSeat?.queued}>
        <pre id="queued-text" dir="auto">${queueSeat?.queued || ""}</pre>
      </div>
      <div class="message-line">
        <span id="queued-meta" class="message-state">${queueWords(queueSeat)}</span>
        <button id="take-back" data-press="take-back" type="button" class="message-act" hidden=${!!shut} disabled=${!live || !store.queueReady("take_back")} onClick=${() => store.queueAction("take_back")}>Take back</button>
        <button id="send-now" data-press="send-now" type="button" class="message-act" disabled=${!live || !store.queueReady("send_now")} hidden=${!!shut || sendRefused(queueSeat)}
          onClick=${() => store.queueAction("send_now")}>Send now</button>
      </div>
    </section>
    <section id="returned-row" class="returned" aria-label="Retained prompt text" hidden=${!entry?.returned}>
      <p class="returned-note">Retained text · your current draft is unchanged</p>
      <pre id="returned-text" class="returned-text" dir="auto">${entry?.returned?.text || ""}</pre>
      <button id="swap-returned" type="button" disabled=${sending} class="btn" onClick=${() => store.swapReturned()}>Swap with draft</button>
    </section>
    ${(agentRow || hands) && html`<${AgentRow} store=${store} ticket=${ticket} entry=${entry} running=${running} hands=${hands} />`}
    <form id="prompt-form" onSubmit=${(e) => {
      e.preventDefault();
      const began = e.submitter?.id === "send" ? store.sendPress : undefined;
      store.sendPress = undefined;
      store.submitPrompt(began);
    }}>
      <p id="target" class="sr-only">${isHelper
        ? `${shut ? "Viewing helper" : asleep ? "Wake" : "Message"} ${recipient} on ${ticket.key} · session ${(active?.session || "").slice(0, 8)}`
        : agent
          ? `Message ${agent.provider} on ${ticket.key} · session ${agent.session.slice(0, 8)}`
          : starts
            ? `${asleep ? `Wake ${ticket.agent.provider}` : "Start an agent"} on ${ticket.key} with the first prompt`
            : "No agent selected"}</p>
      <div class="composer" data-starts=${String(starts)} data-shell=${String(shell)}>
        <p id="session-warning" class="session-warning" hidden=${!!mask || !entry?.review}>
          <span>Session changed. Review the retained draft before sending to this session.</span>
          <button id="review-draft" type="button" class="btn" onClick=${() => store.reviewDraft()}>Use draft for this session</button>
        </p>
        <${ShellNote} id="shell-note" text=${draft} />
        <textarea id="prompt" class="prompt-input" ref=${field} aria-label=${starts ? "First prompt" : "Prompt"} aria-describedby="target" rows="1" dir="auto"
          placeholder=${isHelper ? helperPlaceholder(store, ticket, active, starts, recipient) : entry?.why && agent ? "Say what to do differently…" : mails ? messagePlaceholder : stopping ? `${agent.provider} is stopping · words wait here…` : agent ? messagePlaceholder : starts ? (stopped && store.resumes ? `Resume ${ticket.agent.provider} with these words…` : startPlaceholder(store, ticket, asleep)) : "No agent to message"}
          required=${!starts} disabled=${fieldOff && !keptWords} readOnly=${keptWords}
          value=${draft} onInput=${(e) => {
            mark(e);
            store.setDraft(e.currentTarget.value);
          }}
          onClick=${mark} onKeyUp=${mark} onSelect=${mark}
          onPaste=${(e) => pastePictures(e, pictures || (!!entry && !fieldOff && store.phoneOffline), (files, at) => store.addPromptPictures(files, at), caret)}
          onKeyDown=${(e) => {
            mark(e);
            if (enterSends(e)) {
              e.preventDefault();
              e.currentTarget.form.requestSubmit();
            }
          }}></textarea>
        ${shownPictures.length > 0 && html`<div class="composer-pics"><${PictureList} draft=${{ pictures: shownPictures, sending }} onRemove=${(n) => store.removePromptPicture(n)} /></div>`}
        ${attaches && html`<div id="attach-menu" class="attach-menu" hidden=${!attach}>
          ${pictures && html`<${PicturePick} id="prompt-camera" draft=${entry} caret=${caret} onDone=${closeAttach} label="Take a photo" capture="environment"
            onAdd=${(files, at) => store.addPromptPictures(files, at)}><span>Take a photo</span></${PicturePick}>
          <${PicturePick} id="prompt-picture" draft=${entry} caret=${caret} onDone=${closeAttach} label="Choose from library"
            onAdd=${(files, at) => store.addPromptPictures(files, at)}><span>Choose from library</span></${PicturePick}>`}
          ${store.offersAskFiles && html`<${PicturePick} id="prompt-file" draft=${entry} caret=${caret} onDone=${closeAttach} anyFile=${true} label="Choose file"
            onAdd=${(files, at) => store.addPromptFiles(files, at)}><span>Choose file</span></${PicturePick}>`}
          ${named.length > 0 && html`<button id="attach-note" type="button" class="btn btn-quiet attach-item" aria-expanded=${String(attach === "note")}
            onClick=${() => setAttach(attach === "note" ? "menu" : "note")}><${Icon} name="file" size=${17} /><span>A note on this ticket</span></button>`}
          ${attach === "note" && html`<div class="attach-picks">${named.map((p) => html`<button type="button" class="attach-pick" key=${p.key}
            onClick=${() => put(`the note “${p.title}”`)}>${p.title}</button>`)}</div>`}
          <button id="attach-ticket" type="button" class="btn btn-quiet attach-item" aria-expanded=${String(attach === "ticket")}
            onClick=${() => setAttach(attach === "ticket" ? "menu" : "ticket")}><${Icon} name="kanban" size=${17} /><span>Another ticket</span></button>
          ${attach === "ticket" && html`<div class="attach-picks">${others.map((t) => html`<button type="button" class="attach-pick" key=${t.id}
            onClick=${() => put(t.key)}><b>${t.key}</b><span dir="auto">${t.title}</span></button>`)}
            ${!others.length && html`<p class="field-note">No other ticket yet.</p>`}</div>`}
        </div>`}
        <div class="composer-bar">
          ${attaches && html`<button id="attach" type="button" class="attach-press" aria-label="Attach" aria-expanded=${String(!!attach)}
            aria-controls="attach-menu" onClick=${() => setAttach(attach ? "" : "menu")}><${Icon} name=${attach ? "x" : "plus"} size=${17} /></button>`}
          ${shut
            ? html`<p id="helper-what" class="start-what helper-what"><span dir="auto">${!keptWords ? shut : `not sent${active?.gone ? "" : ` · ${shut}`}`}</span></p>
              ${keptWords && html`<button id="copy-words" type="button" class="btn btn-quiet" onClick=${() => copyWords(store, draft)}>Copy words</button>`}`
            : phoneWaits && !waitStatus && (!kept || waitingLetter(kept))
            ? null
            : mails || waitStatus
            ? html`<p id="away-what" class="start-what"><${Icon} name="moon" size=${13} /><span>${mails && kept && !waitingLetter(kept) ? letterWords(kept) : mails && letter
                ? `One message waits for ${isHelper ? recipient : "this ticket"} · take it back to change it.`
                : waitStatus || `Queues ${store.whenBack}`}</span></p>`
            : starts || (agent && !picks)
            ? null
            : html`<label class="chip-pick mode-pick"><span class="sr-only">Delivery</span>
              <select id="prompt-mode" value=${mode} disabled=${!agent} onChange=${(e) => store.setDelivery(e.currentTarget.value)}>
                <option value="queue">Queue</option>
                <option value="steer" disabled=${steerOff}>${steerOff ? `Steer · ${switching ? "after the restart" : "answer first"}` : "Steer"}</option>
              </select></label>`}
          ${tiers.length > 0 && !mails && !waitStatus && html`<label class="chip-pick tier-pick"><span class="sr-only">Agent tier</span>
            <select id="prompt-tier" value=${pick} onChange=${(e) => store.setPromptTier(e.currentTarget.value)}>
              ${!pick && html`<option value="">Default</option>`}
              ${tiers.map((t) => html`<option key=${t.id} value=${t.id}>${switching && t.id === pick ? `${t.name} · at the turn’s end` : t.name}</option>`)}
            </select></label>`}
          ${!shut && !starts && !mails && !waitStatus && picks && html`<p class="mode-help">${modeHelp(mode, agent)}</p>`}
          ${hands && html`<${HandChip} store=${store} />`}
          <button key=${agent?.session} id="stop" type="button" class="send send-stop" hidden=${!stops} aria-label="Stop the turn"
            onClick=${() => store.stopTurn()}><${Icon} name="stop" size=${16} /></button>
          <button id="send" type="submit" class="send" hidden=${stops} disabled=${sendOff}
            aria-label=${isHelper && starts ? `Wake ${recipient}${draft.trim() ? " with these words" : ""}` : starts ? startLabel(store, ticket, asleep, stopped, !!draft.trim()) : mails ? `Queue for ${store.whenBack}` : shell ? (mode === "steer" ? "Run shell command" : "Queue shell command") : mode === "steer" ? "Send prompt" : "Queue prompt"}>${starts
            ? html`<${Icon} name="play" size=${16} />`
            : html`<${Icon} name="up" size=${18} width=${2.2} />`}</button>
        </div>
      </div>
      <p id="delivery" class="delivery-line" role="status" hidden=${chat || !!passive || sending || (saidByBubble(entry?.latest) && !entry?.error) || (!entry?.error && (ghost || (!tick && !entry?.delivery)))}>${!entry?.error && tick && html`<${Tick} state=${tick} />`}<span>${entry?.error || entry?.delivery || ""}</span></p>
    </form>
  </footer>`;
}

// The heading and its editor (T-530). Details opens it on the phone,
// a press on the title on wider screens. Enter saves and Escape cancels.
function Title({ store, ticket, open, phone, setOpen, pauseRename }) {
  const ask = ticket && store.renaming?.ticket === ticket.id ? store.renaming : undefined;
  const field = useRef();
  // The caret starts at the end: a rename is most often a tweak.
  useLayoutEffect(() => {
    const node = field.current;
    if (node) node.setSelectionRange(node.value.length, node.value.length);
  }, [ask?.ticket]);
  if (ask)
    return html`<form id="rename-form" class="rename" data-acts-on=${editScope(store, ticket)} onSubmit=${(e) => {
      e.preventDefault();
      if (phone) pauseRename();
      store.confirmRename();
    }}>
      <textarea id="rename-title" ref=${field} aria-label=${`Title of ${ticket.key}`} rows="2" dir="auto" maxlength="2048"
        enterkeyhint="done" value=${ask.text} onInput=${(e) => store.setRename(e.currentTarget.value)}
        onKeyDown=${(e) => {
          if (e.key === "Enter" && !e.isComposing) {
            e.preventDefault();
            e.currentTarget.form.requestSubmit();
          } else if (e.key === "Escape") {
            e.preventDefault();
            store.cancelRename();
          }
        }}></textarea>
      <div class="rename-actions">
        <button id="rename-cancel" type="button" class="btn btn-quiet" onClick=${() => store.cancelRename()}>Cancel</button>
        <button id="rename-save" type="submit" class="btn btn-pri" disabled=${!ask.text.trim()}>Save</button>
      </div>
    </form>`;
  // The phone title and metadata share one 44px press. Rename lives in Details.
  if (phone && ticket)
    return html`<h2 class="phone-heading"><${TicketLine} store=${store} ticket=${ticket} phone open=${open} setOpen=${setOpen} /></h2>`;
  const renames = !!ticket && store.canEdit("rename") && !store.editWaiting(ticket, "rename");
  return html`<div class="title-row">
    <h2 id="selection" class=${`${renames || open ? "" : "clamp"}${ticket?.crown ? " crowned" : ""}`} tabindex="-1" dir="auto">${!ticket
      ? "Select a ticket"
      : renames
        ? html`<button id="rename" type="button" class="title-button clamp" aria-describedby="rename-hint"
            onClick=${() => store.startRename()}><${CrownMark} ticket=${ticket} size=${18} />${ticket.title}</button>`
        : html`<${CrownMark} ticket=${ticket} size=${18} />${ticket.title}`}</h2>
    ${renames && html`<span id="rename-hint" class="sr-only">Rename</span>`}
  </div>`;
}

// Whether the card sheet offers this ticket's workspace (T-642): a host
// that takes the choice, and a choice still open, as the TUI's Shift+Tab.
export const choosesWorkspace = (store, ticket) => store.canEdit("workspace") && !!ticket?.workspace?.open;

// The ticket page's tags on one line (T-1219): the tags that fit whole, then
// "+N" for the rest, never one cut mid-word (a single tag too long for the
// line ends in an ellipsis). The room is the line's less its other chips;
// every tag stays in the page, the ones that do not fit out of the flow, so
// each is measured again as the line widens. The card sheet (or, on a host
// that edits nothing, the line opened in place) shows every one.
const TAG_GAP = 8;
const MORE_ROOM = 34;
function LineTags({ ticket, all }) {
  const tags = ticket.tags || [];
  const ref = useRef();
  const [fit, setFit] = useState(tags.length);
  useLayoutEffect(() => {
    const node = ref.current;
    const line = node?.parentElement;
    const row = line?.parentElement;
    if (!node || !line) return;
    const measure = () => {
      if (!line.getClientRects().length) return;
      // A tag squeezed to its ellipsis is measured at its whole width.
      const widths = [...node.querySelectorAll(".tag")].map((k) => Math.max(k.getBoundingClientRect().width, k.scrollWidth));
      const style = getComputedStyle(line);
      const gap = parseFloat(style.columnGap) || 0;
      let lineRoom = line.clientWidth;
      if (row) {
        const rowStyle = getComputedStyle(row);
        const rowGap = parseFloat(rowStyle.columnGap) || 0;
        lineRoom = row.clientWidth - (parseFloat(rowStyle.paddingLeft) || 0) - (parseFloat(rowStyle.paddingRight) || 0);
        for (const sib of row.children) {
          if (sib === line || !sib.getClientRects().length) continue;
          const sibStyle = getComputedStyle(sib);
          if (sibStyle.position === "absolute" || sibStyle.flexBasis === "100%") continue;
          lineRoom -= sib.getBoundingClientRect().width + rowGap;
        }
      }
      let room = lineRoom - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0);
      for (const other of line.children) {
        if (other === node || !other.getClientRects().length) continue;
        if (getComputedStyle(other).position === "absolute") continue;
        room -= other.getBoundingClientRect().width + gap;
      }
      let n = 0;
      let used = 0;
      while (n < widths.length) {
        const next = used + (n ? TAG_GAP : 0) + widths[n];
        if (next + (n + 1 < widths.length ? MORE_ROOM : 0) > room) break;
        used = next;
        n++;
      }
      const tagRoom = room - (widths.length > 1 ? MORE_ROOM : 0);
      setFit(tagRoom < 48 ? 0 : Math.max(1, n));
    };
    measure();
    if (typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(measure);
    if (row) watch.observe(row);
    watch.observe(line);
    return () => watch.disconnect();
  }, [tags.map((t) => t.name).join("\n")]);
  if (!tags.length) return null;
  const shown = all ? tags.length : Math.min(fit, tags.length);
  return html`<span class="line-tags" ref=${ref}><span class=${`tags${shown ? "" : " tags-none"}`}>${tags.map((t, i) => html`<span class=${`tag tint-${t.tint}${i < shown ? "" : " tag-off"}`} key=${`${t.group}:${t.name}`}>${t.name}</span>`)}</span>${shown < tags.length && html`<span class="tags-more">+${tags.length - shown}<span class="sr-only"> more</span></span>`}</span>`;
}

// One press opens the card sheet or expands the read-only title and tags.
// On phones the title takes the place of the tag strip. Isolate the crown's
// English screen reader text so the actual title determines its direction.
function TicketLine({ store, ticket, open, setOpen, phone }) {
  const moves = store.canEdit("move");
  const tags = store.canEdit("tag") && store.board.allowedTags.length > 0;
  const add = tags && !ticket.tags?.length;
  const chooses = choosesWorkspace(store, ticket);
  const archives = store.canEdit("archive");
  const crowns = store.canEdit("crown");
  const chips = phone ? html`
    <span id="selection" class=${ticket.crown ? "crowned" : ""} tabindex="-1" dir="auto">
      ${ticket.crown && html`<bdi dir="ltr"><${CrownMark} ticket=${ticket} size=${18} /></bdi>`}${ticket.title}</span>
    <span class="phone-meta"><span class="selection-key">${ticket.key}</span> · <bdi class="chip-column">${ticket.column}</bdi>${ticket.agent && ` · ${ticket.agent.provider}`}</span>
    ${open && html`<${Tags} ticket=${ticket} />`}
    <${WorktreeMark} ticket=${ticket} count=${true} />` : html`
    <span class="selection-key">${ticket.key}</span><${LineTags} ticket=${ticket} all=${open} />
    ${add && html`<span class="chip chip-quiet add-tag"><${Icon} name="plus" size=${12} width=${2.4} /><span>Tag</span></span>`}
    <span class="chip chip-column">${ticket.column}${moves && html`<${Icon} name="chevronDown" size=${12} width=${2.4} />`}</span>
    <${WorktreeMark} ticket=${ticket} count=${true} />`;
  if (phone ? !store.opensCardSheet(ticket) : !moves && !tags && !chooses && !archives && !crowns)
    return html`<button id="line-open" type="button" class="chips chips-edit" aria-expanded=${String(open)}
      aria-label=${open ? "Show less" : "Show the whole title and every tag"} onClick=${() => setOpen(!open)}>${chips}</button>`;
  const verbs = [moves && "move", tags && "tag", crowns && "crown", archives && "archive"].filter(Boolean);
  const said = verbs.length > 1 ? `${verbs.slice(0, -1).join(", ")} or ${verbs.at(-1)}` : verbs[0] || "";
  const edits = said && `${said[0].toUpperCase()}${said.slice(1)} this ticket`;
  const hint = !chooses ? edits || "Ticket actions" : edits ? `${edits}, or choose its workspace` : "Choose this ticket’s workspace";
  return html`<button id="card-line" type="button" class="chips chips-edit" aria-haspopup="dialog" aria-describedby="card-line-hint"
      onClick=${() => store.openCardSheet(ticket.id)}>${chips}</button>
    <span id="card-line-hint" class="sr-only">${hint}</span>`;
}

// What the crown did, in a sentence (T-623), by the card's word. A word
// this page does not know is said as the host spells it.
const CROWN_DID = {
  moved: "moved this ticket",
  renamed: "renamed this ticket",
  tagged: "tagged this ticket",
  note: "wrote a note here",
  workspace: "set this ticket’s workspace",
  created: "filed this ticket",
  started: "started this agent",
  woken: "woke this agent",
  parked: "parked this agent",
  asked: "queued words for this agent",
  sent: "sent this agent words",
  answered: "answered this agent",
  "accepted plan": "accepted this agent’s plan",
  "denied permission": "denied this agent’s permission",
  merged: "merged this ticket",
};
export function crownSentence(touch) {
  // A worker's news woke the crown: `by` is the worker.
  if (touch.action === "woke") return touch.by ? `${touch.by}’s news woke this agent` : "A worker’s news woke this agent";
  const did = CROWN_DID[touch.action] || touch.action;
  return touch.by ? `${touch.by}’s agent ${did}` : `The crown ${did}`;
}

// A ticket the crown touched says what it did, at the transcript's top (T-623),
// where no conversation says it: a conversation from a host that reads the
// crown's acts says each at its time (T-1264).
function CrownLine({ store, ticket, chatMode }) {
  const touch = ticket && crownTouch(store.board, ticket);
  if (!touch) return null;
  const chatShown = chatMode ?? store.chatShown;
  // The crown's own woken ticket, a page with no conversation, and a
  // conversation not yet read say nothing here (T-1600).
  if (ticket.crown && touch.action === "woke") return null;
  if (ticket.agent && store.chatCapable && (!chatShown || !store.entry?.chat || store.entry.chat.acts)) return null;
  const ago = agoWords(store.board, touch.at);
  return html`<div id="crown-line" class="crown-line">
    <${Icon} name="crown" size=${15} width=${2.2} />
    <p>${crownSentence(touch)}${ago && ` · ${ago}`}</p>
  </div>`;
}

// What the ticket page says over an empty or a parked seat (T-498, T-510).
// The board's computers (T-1618), each a monochrome mark: its name and what
// it is doing. A board on one computer draws none, so its page is as it was.
export function HostChips({ store }) {
  const chips = store.hostChips;
  if (!chips.length) return null;
  return html`<ul id="host-chips" class="host-chips" aria-label="Computers">
    ${chips.map((c) => html`<li key=${c.key} class="host-chip" data-state=${c.state === "Asleep" ? "asleep" : c.state === "Needs you" ? "needs" : "awake"}>
      ${c.name} · ${c.state}</li>`)}
  </ul>`;
}

// The ticket's agent runs on a computer that is asleep (T-1618), or one
// this page cannot reach (T-1630): said, so nothing reads as sent to it,
// and never sent to another computer instead.
function HostAsleep({ store, ticket }) {
  const asleep = store.ownerAsleep(ticket);
  if (!asleep) return null;
  return html`<p id="host-asleep" class="agent-line host-line" role="status">
    <span class="host-chip" data-state="asleep">${hostState(asleep)}</span>
    <span>${ticket.agent ? "Its agent runs there." : "Its session is there; this page has not read it yet."} ${asleep.unreachable ? "This page has no way to reach it: starts, live actions and words wait until it can."
        : store.mailsPrompt(ticket) ? "Words you write wait at the relay for it." : "Starts and live actions wait until it wakes."}</span></p>`;
}

// Where a start goes when two or more computers are awake (T-1618): a
// compact pick, the last one chosen while it is awake, else the least busy.
function HostPick({ store, ticket }) {
  const choices = store.startChoices(ticket);
  if (!choices.length) return null;
  const on = store.startHost(ticket);
  return html`<label class="chip-pick host-pick"><span class="host-pick-on">On:</span>
    <select id="start-host" value=${on} onChange=${(e) => store.setStartOn(e.currentTarget.value)}>
      ${choices.map((c) => html`<option key=${c.key} value=${c.key} selected=${c.key === on}>${c.name}</option>`)}
    </select></label>`;
}

function seatWords(store, agent) {
  const what = agent ? `${agent.provider} is asleep on this ticket.` : "No agent on this ticket.";
  const it = agent ? "it" : "one";
  if (!store.startsAgents || (store.steady && !store.hostSaid("start")))
    return `${what} ${agent ? "Wake" : "Start"} ${it} at your terminal.`;
  return what;
}

// The divider between the ticket and a note's pane (T-701): the note's name
// at the left, a press back; which one this is of them at the right, a
// press on to the next. The transcript's pane draws none.
function PaneBar({ store, ticket, panes, at, onBack }) {
  const notes = panes.length - 1;
  const last = at === panes.length - 1;
  const name = panes[at].name;
  const rhs = `${at}/${notes}`;
  return html`<div id="pane-bar" class="pane-bar" data-pane=${at}>
    <button id="pane-name" type="button" class="pane-name" aria-label=${`${name} · back`}
      onClick=${() => {
        onBack?.();
        store.showPane(ticket.id, at - 1);
      }}>
      <span class="pane-arrow" aria-hidden="true">‹</span><span dir="auto">${name}</span></button>
    <span class="pane-rule" aria-hidden="true"></span>
    <button id="pane-next" type="button" class="pane-next" disabled=${last}
      aria-label=${last ? rhs : `${rhs} · next note`}
      onClick=${() => store.showPane(ticket.id, at + 1)}><span>${rhs}</span>${!last && html`<span class="pane-arrow" aria-hidden="true">›</span>`}</button>
  </div>`;
}

const TAB_SLIDE_MS = 340;

function measureTicketTabStops(nav, stops) {
  if (!nav) return [];
  return stops.map((s) => {
    const el = nav.querySelector(`#${s.id}`);
    return el
      ? { x: el.offsetLeft, y: el.offsetTop, w: el.offsetWidth, h: el.offsetHeight, el, key: s.key }
      : { x: 0, y: 0, w: 0, h: 44, el: null, key: s.key };
  });
}

function applyTicketTabMarker(nav, rects, p) {
  if (!nav || !rects.length) return;
  const m = mixTrackMark(rects, p);
  if (!m) return;
  nav.style.setProperty("--mark-x", `${m.x.toFixed(2)}px`);
  nav.style.setProperty("--mark-y", `${m.y.toFixed(2)}px`);
  nav.style.setProperty("--mark-w", `${m.w.toFixed(2)}px`);
  nav.style.setProperty("--mark-h", `${m.h.toFixed(2)}px`);
  for (const btn of nav.querySelectorAll("button[data-lit]")) delete btn.dataset.lit;
  if (rects[m.lit]?.el) rects[m.lit].el.dataset.lit = "true";
}

function PeerTabSlot({ dir, children }) {
  const ref = useRef();
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node) return;
    for (const el of node.querySelectorAll("[id]")) el.removeAttribute("id");
  });
  return html`<div class="detail-tab-page detail-tab-peer" data-dir=${dir > 0 ? "next" : "prev"}
    ref=${ref} aria-hidden="true" inert=${true}>${children}</div>`;
}

export function Detail({ store, bp }) {
  const ticket = store.currentTicket;
  const entry = store.entry;
  const live = store.live;
  const isHelper = store.viewingHelper(ticket);
  const active = ticket ? store.activeAgent(ticket) : undefined;
  const agent = ticket?.agent;
  const asleep = !isHelper && agent?.state === "sleeping";
  const since = store.board && stateAge(store.board, active);
  const start = store.startOf(ticket);
  // The seat a start reaches (T-510): empty, or a parked agent it wakes.
  // A session on an asleep computer (T-1618) is its: no start, wake or
  // resume from here, which would put a second agent on another computer.
  const hostAsleep = !!store.ownerAsleep(ticket);
  const seatOpen = !!ticket && !isHelper && (!agent || asleep) && !hostAsleep;
  // No agent yet, and one can be started from here (T-2137).
  const unstarted = seatOpen && !agent && store.startsAgents && store.steady;
  // The panes (T-701): the transcript, then the notes in their order, the
  // description first, and a note on its way last. Which one is shown is
  // the store's, so a swipe, the bar and Back agree.
  const panes = ticket ? store.panesOf(ticket) : [{ kind: "transcript", name: "Transcript" }];
  const at = ticket ? store.paneAt(ticket) : 0;
  const phone = bp === "phone";
  const view = store.viewOf(ticket);
  const track = useRef();
  const tabsRef = useRef(null);
  const tabViewportRef = useRef(null);
  const tabTrackRef = useRef(null);
  const [peerSlide, setPeerSlide] = useState(null);
  const tabMotionRef = useRef({
    timer: 0,
    wasTicketId: ticket?.id,
    wasOpen: store.detailOpen,
    wasTabKey: ticket ? currentTicketTabKey(store, ticket, at, view) : "chat",
    wasAt: at,
    wasView: view,
    pendingDrag: null,
    dragging: false,
    viaPane: false,
  });

  useLayoutEffect(() => {
    const node = track.current;
    const host = phone ? tabViewportRef.current || node : node;
    if (!node || !host || !ticket) return;
    if (phone && (view || at === 0)) return;
    return swipePanes(node, (step) => {
      if (phone) tabMotionRef.current.viaPane = true;
      store.showPane(ticket.id, at + step);
    }, {
      host,
      exclude: phone ? ".detail-head, .ticket-tabs, .agent-switcher, .pane-bar, .composer-area, .keys-area, #needs-sheet" : undefined,
      canPrev: !phone || at > 0,
      canNext: !phone || at < panes.length - 1,
    });
  }, [ticket?.id, at, view, panes.length, phone]);

  const stops = ticket ? ticketTabStops(store, ticket, panes) : [];
  const activeTabKey = ticket ? currentTicketTabKey(store, ticket, at, view) : "chat";

  const clearTabDom = () => {
    const st = tabMotionRef.current;
    clearTimeout(st.timer);
    st.timer = 0;
    st.dragging = false;
    const tr = tabTrackRef.current;
    if (tr) {
      delete tr.dataset.sliding;
      tr.style.removeProperty("--tab-drag");
    }
    const nav = tabsRef.current;
    if (nav) {
      delete nav.dataset.sliding;
      for (const btn of nav.querySelectorAll("button[data-lit]")) delete btn.dataset.lit;
    }
  };

  useLayoutEffect(() => {
    const host = tabViewportRef.current;
    if (!phone || !host || !ticket?.id) {
      clearTabDom();
      setPeerSlide(null);
      return;
    }
    const prefetched = new Set();
    const liveTicket = () => {
      if (!store.detailOpen) return null;
      const cur = store.currentTicket;
      return cur?.id === ticket.id ? cur : null;
    };
    const getStops = () => {
      const cur = liveTicket();
      return cur ? ticketTabStops(store, cur, store.panesOf(cur)) : [];
    };
    const getIdx = () => {
      const cur = liveTicket();
      if (!cur) return 0;
      const list = ticketTabStops(store, cur, store.panesOf(cur));
      const key = currentTicketTabKey(store, cur, store.paneAt(cur), store.viewOf(cur));
      const found = list.findIndex((s) => s.key === key);
      return found >= 0 ? found : 0;
    };
    const resetAll = () => {
      prefetched.clear();
      clearTabDom();
      setPeerSlide(null);
    };
    const settleAfter = (ms = TAB_SLIDE_MS) => {
      const st = tabMotionRef.current;
      clearTimeout(st.timer);
      st.timer = setTimeout(() => {
        st.timer = 0;
        resetAll();
      }, ms);
    };
    const onEnd = (event) => {
      const tr = tabTrackRef.current;
      const nav = tabsRef.current;
      const mark = nav?.querySelector(".ticket-tab-mark");
      if (event.propertyName !== "transform") return;
      if (event.target !== tr && event.target !== mark) return;
      if (tr?.dataset.sliding === "drag" || nav?.dataset.sliding === "drag") return;
      resetAll();
    };
    host.addEventListener("transitionend", onEnd);
    const cleanup = swipeTrack(host, {
      getIndex: getIdx,
      getCount: () => getStops().length,
      canStart: () => !!liveTicket(),
      exclude: ".detail-head, .ticket-tabs, .agent-switcher, .pane-bar, .composer-area, .keys-area, #needs-sheet",
      allowDir: (dx) => {
        const cur = liveTicket();
        if (!cur) return false;
        const curView = store.viewOf(cur);
        const curAt = store.paneAt(cur);
        const curPanes = store.panesOf(cur);
        if (!curView && curAt > 0) {
          if (dx > 0) return false;
          if (curAt < curPanes.length - 1) return false;
        }
        const idx = getIdx();
        if (idx === 0 && dx > 0) return false;
        return true;
      },
      onDragStart: (idx) => {
        if (!liveTicket()) return;
        const st = tabMotionRef.current;
        clearTimeout(st.timer);
        st.timer = 0;
        st.pendingDrag = null;
        st.viaPane = false;
        st.dragging = true;
        prefetched.clear();
        const tr = tabTrackRef.current;
        if (tr) {
          tr.dataset.sliding = "drag";
          tr.style.setProperty("--tab-drag", "0px");
        }
        const nav = tabsRef.current;
        if (nav) {
          nav.dataset.sliding = "drag";
          applyTicketTabMarker(nav, measureTicketTabStops(nav, getStops()), idx);
        }
      },
      onDrag: ({ offset, index, p }) => {
        if (!liveTicket()) {
          resetAll();
          return;
        }
        const list = getStops();
        const dir = offset < 0 ? 1 : offset > 0 ? -1 : 0;
        const peer = dir !== 0 ? list[index + dir] : null;
        if (peer && !prefetched.has(peer.key)) {
          prefetched.add(peer.key);
          if (peer.key === "notes") store.loadNotes();
          else if (peer.key === "chat" && store.chatShown) store.preview();
          else if (peer.key === "terminal" && !store.chatShown) store.preview();
        }
        setPeerSlide((prev) => {
          if (!peer) return null;
          if (prev?.key === peer.key && prev?.dir === dir && !prev?.paneAt) return prev;
          return { key: peer.key, dir, paneAt: 0 };
        });
        const tr = tabTrackRef.current;
        if (tr) {
          tr.dataset.sliding = "drag";
          tr.style.setProperty("--tab-drag", `${offset.toFixed(2)}px`);
        }
        const nav = tabsRef.current;
        if (nav) {
          nav.dataset.sliding = "drag";
          applyTicketTabMarker(nav, measureTicketTabStops(nav, list), p);
        }
      },
      onCommit: ({ from, to, offset, width }) => {
        const list = getStops();
        tabMotionRef.current.dragging = false;
        tabMotionRef.current.pendingDrag = {
          fromKey: list[from]?.key,
          fromIdx: from,
          toIdx: to,
          offset,
          width,
        };
      },
      onSnap: (atOrigin, { index }) => {
        tabMotionRef.current.dragging = false;
        prefetched.clear();
        if (atOrigin || !liveTicket()) {
          resetAll();
          return;
        }
        const tr = tabTrackRef.current;
        if (tr) {
          tr.dataset.sliding = "snap";
          tr.style.setProperty("--tab-drag", "0px");
        }
        const nav = tabsRef.current;
        if (nav) {
          nav.dataset.sliding = "move";
          applyTicketTabMarker(nav, measureTicketTabStops(nav, getStops()), index);
        }
        settleAfter(TAB_SLIDE_MS);
      },
      onCancel: resetAll,
      onStep: (_step, nextIdx) => {
        const st = tabMotionRef.current;
        st.dragging = false;
        prefetched.clear();
        const cur = liveTicket();
        if (!cur) {
          st.pendingDrag = null;
          resetAll();
          return;
        }
        const before = currentTicketTabKey(store, cur, store.paneAt(cur), store.viewOf(cur));
        const list = getStops();
        list[nextIdx]?.activate();
        const afterCur = liveTicket();
        const after = afterCur
          ? currentTicketTabKey(store, afterCur, store.paneAt(afterCur), store.viewOf(afterCur))
          : before;
        if (!afterCur || after === before) {
          st.pendingDrag = null;
          resetAll();
        }
      },
    });
    return () => {
      host.removeEventListener("transitionend", onEnd);
      cleanup();
      clearTabDom();
    };
  }, [store, ticket?.id, phone]);

  const stopsKey = stops.map((s) => s.key).join(",");
  useLayoutEffect(() => {
    const st = tabMotionRef.current;
    const reduced = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    const sameTicket = st.wasTicketId === ticket?.id && st.wasOpen && store.detailOpen;
    const prevKey = st.wasTabKey;
    const prevAt = st.wasAt;
    const prevView = st.wasView;
    const dragCommit = st.pendingDrag;
    const viaPane = st.viaPane;
    st.pendingDrag = null;
    st.viaPane = false;
    st.wasTicketId = ticket?.id;
    st.wasOpen = store.detailOpen;
    st.wasTabKey = activeTabKey;
    st.wasAt = at;
    st.wasView = view;

    if (!phone || !ticket || !store.detailOpen || reduced || !sameTicket) {
      clearTabDom();
      if (peerSlide) setPeerSlide(null);
      return;
    }
    if (prevKey === activeTabKey) {
      if (!st.dragging && (tabTrackRef.current?.dataset.sliding === "drag" || peerSlide)) {
        clearTabDom();
        setPeerSlide(null);
      } else if (st.dragging && peerSlide && !stops.some((s) => s.key === peerSlide.key)) {
        const curIdx = stops.findIndex((s) => s.key === activeTabKey);
        const nextPeer = curIdx >= 0 ? stops[curIdx + peerSlide.dir] : null;
        setPeerSlide(nextPeer ? { key: nextPeer.key, dir: peerSlide.dir, paneAt: 0 } : null);
      }
      return;
    }

    const toIdx = stops.findIndex((s) => s.key === activeTabKey);
    const fromIdx = stops.findIndex((s) => s.key === prevKey);
    if (toIdx < 0 || fromIdx < 0 || toIdx === fromIdx) {
      clearTabDom();
      setPeerSlide(null);
      return;
    }

    const nav = tabsRef.current;
    const rects = measureTicketTabStops(nav, stops);
    // When swipePanes (or #pane-name) steps an open note reader back to the
    // transcript (at: 1 -> 0), .pane-track already slides the panes; glide only
    // the tab bar marker instead of restarting a second .detail-tabs-track slide.
    if (viaPane && !prevView && prevAt > 0 && !view && at === 0 && !dragCommit) {
      const tr = tabTrackRef.current;
      if (tr) {
        delete tr.dataset.sliding;
        tr.style.removeProperty("--tab-drag");
      }
      if (peerSlide) setPeerSlide(null);
      clearTimeout(st.timer);
      if (nav && rects.length) {
        nav.dataset.sliding = "drag";
        applyTicketTabMarker(nav, rects, fromIdx);
        void nav.offsetWidth;
        nav.dataset.sliding = "move";
        applyTicketTabMarker(nav, rects, toIdx);
        st.timer = setTimeout(() => {
          st.timer = 0;
          clearTabDom();
        }, TAB_SLIDE_MS);
      }
      return;
    }

    const host = tabViewportRef.current;
    const tr = tabTrackRef.current;
    const width = dragCommit?.width || host?.getBoundingClientRect?.().width || host?.clientWidth || 0;
    const forward = toIdx > fromIdx;
    const peerDir = forward ? -1 : 1;
    const startDrag = dragCommit
      ? (forward ? width + dragCommit.offset : dragCommit.offset - width)
      : (forward ? width : -width);

    clearTimeout(st.timer);
    setPeerSlide({ key: prevKey, dir: peerDir, paneAt: !prevView && prevAt > 0 ? prevAt : 0 });
    if (tr && width > 0) {
      tr.dataset.sliding = "drag";
      tr.style.setProperty("--tab-drag", `${startDrag.toFixed(2)}px`);
    }
    if (nav && rects.length) {
      const p0 = dragCommit && width > 0
        ? Math.max(0, Math.min(rects.length - 1, fromIdx - dragCommit.offset / width))
        : fromIdx;
      nav.dataset.sliding = "drag";
      applyTicketTabMarker(nav, rects, p0);
    }

    void tr?.offsetWidth;
    void nav?.offsetWidth;

    if (tr && width > 0) {
      tr.dataset.sliding = "move";
      tr.style.setProperty("--tab-drag", "0px");
    }
    if (nav && rects.length) {
      nav.dataset.sliding = "move";
      applyTicketTabMarker(nav, rects, toIdx);
    }
    st.timer = setTimeout(() => {
      st.timer = 0;
      clearTabDom();
      setPeerSlide(null);
    }, TAB_SLIDE_MS);
  }, [phone, ticket?.id, store.detailOpen, activeTabKey, at, view, stopsKey]);

  const anim = animOf(active);
  const agentRow = !!active && !view && at === 0 && store.chatShown;
  const details = view === "details";
  // What Details says before its choices: who holds the seat and since
  // when, its tier, and how the ticket came to be.
  const tier = isHelper
    ? active?.tier || store.board?.tierNamed(active?.tier)?.name
    : store.board?.tierNamed(agent?.tier || ticket?.tier)?.name;
  const made = ticket ? agoWords(store.board, ticket.created) : "";
  const activeState = !active
    ? ""
    : active.gone
      ? "gone"
      : isCrashed(active)
        ? "crashed"
        : active.state === "exited"
          ? "ended"
          : store.stopped(ticket)
            ? exitWords(active).toLowerCase()
            : active.state;
  const facts = !ticket ? [] : [
    ["Agent", active ? `${isHelper ? `${active.name} (${active.provider})` : active.provider} · ${activeState}${since ? ` · ${since}` : ""}` : "none yet"],
    tier && ["Tier", tier],
    made && ["Filed", made],
    ticket.notes > 0 && ["Notes", String(ticket.notes)],
  ].filter(Boolean);
  // The header opened in place (T-1219), for one ticket at a time.
  const [opened, setOpened] = useState();
  const [saved, pauseRename] = useTapPause();
  const open = !!ticket && opened === ticket.id;
  const setOpen = (on) => setOpened(on ? ticket.id : undefined);
  // The other tickets that need you, counted on a phone's Back (T-2141).
  const others = phone && ticket ? store.needsElsewhere.filter((row) => !row.here).length : 0;
  const shin = active && html`<span class="detail-shin"><${Shin} scale=${2} anim=${anim} /></span>`;

  const renderTranscriptSection = (chatMode) => {
    const row = !!active && chatMode;
    return html`<section class="pane pane-transcript" aria-label="Transcript" aria-hidden="false">
      <div class="detail-scroll">
        <${CrownLine} store=${store} ticket=${ticket} chatMode=${chatMode} />
        ${ticket && html`<${HostAsleep} store=${store} ticket=${ticket} />`}
        ${store.stopped(ticket) && !hostAsleep && html`<${StoppedLine} store=${store} ticket=${ticket} />`}
        ${active?.startup_notice && html`<p class="agent-line" role="status">${active.startup_notice}</p>`}
        ${!isHelper && agent?.state === "stopping" && html`<div id="stopping-line" class="agent-line stopping-line" role="status">
          <p><${Icon} name="spinner" size=${15} width=${2.4} cls="spin" /><b>Stopping…</b></p>
          <p class="stopped-why">${agent.provider} is stopping. Words typed below wait here until it has stopped; then Resume or Start fresh takes them.</p>
        </div>`}
        ${seatOpen && html`<div class=${unstarted ? "agent-line agent-unstarted" : "agent-line"} role="group" aria-label="Agent">
          <p id="agent-state" class="agent-state">${unstarted ? "No agent on this ticket yet. Write what it should do, or start on the title." : seatWords(store, agent)}</p>
          ${store.startsAgents && store.steady && html`<${StartButton} store=${store} ticket=${ticket} />`}
          ${store.startsAgents && store.steady && html`<${HostPick} store=${store} ticket=${ticket} />`}
        </div>`}
        ${ticket && !isHelper && !(agent && chatMode) && html`<${StartReceipt} item=${start} agent=${agent} />`}
        ${ticket && !active && html`<${TicketHands} store=${store} ticket=${ticket} />`}
        <${Output} store=${store} ticket=${ticket} entry=${entry} live=${live} agentRow=${row} chatMode=${chatMode} />
        ${!ticket && html`<div class="detail-empty"><${Shin} size="medium" scale=${4} /><p>Pick a ticket to read its agent’s output and send it a prompt.</p></div>`}
      </div>
    </section>`;
  };

  const renderPeerTab = (tabKey, peerPaneAt = 0) => {
    if (!ticket) return null;
    if (tabKey === "details") {
      return html`
        <${AgentSwitcher} store=${store} ticket=${ticket} />
        <section class="details-scroll details-view" aria-label="Details">
          <${DetailsPane} key=${`peer:${ticket.id}`} store=${store} ticket=${ticket} facts=${facts} phone=${phone} shin=${shin} saved=${saved} />
        </section>`;
    }
    if (tabKey === "notes") {
      const noteIdx = peerPaneAt > 0 && panes[peerPaneAt] ? peerPaneAt : panes.length - 1 === 1 && panes[1] ? 1 : 0;
      if (!noteIdx) {
        return html`<section class="details-scroll" aria-label="Notes">
          <${NotesList} store=${store} ticket=${ticket} panes=${panes} />
        </section>`;
      }
      return html`
        <${AgentSwitcher} store=${store} ticket=${ticket} />
        <${PaneBar} store=${store} ticket=${ticket} panes=${panes} at=${noteIdx} />
        <div class="panes">
          <div class="pane-track" style=${{ "--pane": 0 }}>
            <section class="pane pane-note" aria-label=${panes[noteIdx].name}>
              <${NotePane} store=${store} ticket=${ticket} pane=${panes[noteIdx]} shown=${false} />
            </section>
          </div>
        </div>
        <${Composer} store=${store} ticket=${ticket} entry=${entry} live=${live} agentRow=${false} chatMode=${false} onTranscriptPane=${false} />`;
    }
    const chatMode = tabKey === "chat";
    return html`
      <${AgentSwitcher} store=${store} ticket=${ticket} />
      <div class="panes">
        <div class="pane-track" style=${{ "--pane": 0 }}>
          ${renderTranscriptSection(chatMode)}
        </div>
      </div>
      ${!chatMode && store.keysDrawn(ticket)
        ? html`<${KeyBar} store=${store} ticket=${ticket} />`
        : html`<${Composer} store=${store} ticket=${ticket} entry=${entry} live=${live} agentRow=${!!active && chatMode} chatMode=${chatMode} />`}`;
  };

  const activeBody = html`
    ${ticket && (!view || details) && html`<${AgentSwitcher} store=${store} ticket=${ticket} />`}
    ${ticket && at > 0 && !view && html`<${PaneBar} store=${store} ticket=${ticket} panes=${panes} at=${at}
      onBack=${phone ? () => { tabMotionRef.current.viaPane = true; } : undefined} />`}
    ${details && html`<section id="details" class="details-scroll details-view" aria-label="Details">
      <${DetailsPane} key=${ticket.id} store=${store} ticket=${ticket} facts=${facts} phone=${phone} shin=${shin} saved=${saved} />
    </section>`}
    ${view === "notes" && html`<section id="notes" class="details-scroll" aria-label="Notes">
      <${NotesList} store=${store} ticket=${ticket} panes=${panes} />
    </section>`}
    <div class="panes" ref=${track} hidden=${!!view}>
      <div class="pane-track" style=${{ "--pane": at }}>
        <section class="pane pane-transcript" aria-label="Transcript" aria-hidden=${String(at !== 0)} inert=${at !== 0 || undefined}>
          <div class="detail-scroll">
            <${CrownLine} store=${store} ticket=${ticket} />
            ${ticket && html`<${HostAsleep} store=${store} ticket=${ticket} />`}
            ${store.stopped(ticket) && !hostAsleep && html`<${StoppedLine} store=${store} ticket=${ticket} />`}
            ${active?.startup_notice && html`<p class="agent-line" role="status">${active.startup_notice}</p>`}
            ${!isHelper && agent?.state === "stopping" && html`<div id="stopping-line" class="agent-line stopping-line" role="status">
              <p><${Icon} name="spinner" size=${15} width=${2.4} cls="spin" /><b>Stopping…</b></p>
              <p class="stopped-why">${agent.provider} is stopping. Words typed below wait here until it has stopped; then Resume or Start fresh takes them.</p>
            </div>`}
            ${seatOpen && html`<div class=${unstarted ? "agent-line agent-unstarted" : "agent-line"} role="group" aria-label="Agent">
              <p id="agent-state" class="agent-state">${unstarted ? "No agent on this ticket yet. Write what it should do, or start on the title." : seatWords(store, agent)}</p>
              ${store.startsAgents && store.steady && html`<${StartButton} store=${store} ticket=${ticket} />`}
              ${store.startsAgents && store.steady && html`<${HostPick} store=${store} ticket=${ticket} />`}
            </div>`}
            ${ticket && !isHelper && !(agent && store.chatShown) && html`<${StartReceipt} item=${start} agent=${agent} />`}
            ${ticket && !active && html`<${TicketHands} store=${store} ticket=${ticket} />`}
            <${Output} store=${store} ticket=${ticket} entry=${entry} live=${live} agentRow=${agentRow} />
            ${!ticket && html`<div class="detail-empty"><${Shin} size="medium" scale=${4} /><p>Pick a ticket to read its agent’s output and send it a prompt.</p></div>`}
          </div>
        </section>
        ${ticket && panes.slice(1).map((pane, i) => html`<section class="pane pane-note" key=${pane.key} aria-label=${pane.name}
            aria-hidden=${String(at !== i + 1)} inert=${at !== i + 1 || undefined}>
          <${NotePane} store=${store} ticket=${ticket} pane=${pane} shown=${at === i + 1} />
        </section>`)}
      </div>
    </div>
    ${view
      ? null
      : ticket && at === 0 && !store.chatShown && store.keysDrawn(ticket)
        ? html`<${KeyBar} store=${store} ticket=${ticket} />`
        : html`<${Composer} store=${store} ticket=${ticket} entry=${entry} live=${live} agentRow=${agentRow} />`}`;

  return html`<article id="detail" aria-labelledby="selection" data-head=${open ? "open" : undefined}
    inert=${(phone && !store.detailOpen) || undefined}>
    <header class="detail-head">
      <button id="back" type="button" class="icon-btn" aria-label=${others ? `Back · ${others} more ${others === 1 ? "needs" : "need"} you` : "Back"}
        onClick=${() => store.back()}><${Icon} name=${phone ? "chevronLeft" : "back"} size=${22} />${others > 0 && html`<span class="back-count" aria-hidden="true">${others}</span>`}</button>
      <button id="close-detail" type="button" class="icon-btn" aria-label="Close" onClick=${() => store.back()}><${Icon} name="x" size=${20} /></button>
      <div class="detail-title">
        <${Title} store=${store} ticket=${ticket} phone=${phone} open=${open} setOpen=${setOpen} pauseRename=${pauseRename} />
        ${active && html`<span id="agent-word" class="sr-only">${isHelper ? helperRecipient(active) : active.provider} · ${active.state}${since ? ` · ${since}` : ""}</span>`}
        ${ticket && !phone && html`<div class="ticket-line">
          ${!agentRow && shin}
          <${TicketLine} store=${store} ticket=${ticket} open=${open} setOpen=${setOpen} />
        </div>`}
      </div>
      ${phone && (store.link === "live" || store.calm
        ? html`<button id="detail-link" type="button" class="pill-button" aria-label="Live. Settings" aria-haspopup="dialog"
            onClick=${() => store.openSettings(true)}><span class="pill"><span class="dot"></span>Live<${Icon} name="settings" size=${17} /></span></button>`
        : html`<${Pill} store=${store} id="detail-link" compact=${!phone} gear=${phone} />`)}
      ${ticket && !phone && html`<${NeedsMark} store=${store} />`}
      ${!phone && store.opensCardSheet(ticket) && html`<button id="ticket-more" type="button" class="icon-btn" aria-haspopup="dialog"
        aria-label=${`Actions for ${ticket.key}`} onClick=${() => store.openCardSheet(ticket.id)}><${Icon} name="more" size=${22} width=${3} /></button>`}
    </header>
    ${ticket && !phone && html`<${NeedsSheet} store=${store} />`}
    ${ticket && html`<${TicketTabs} store=${store} ticket=${ticket} panes=${panes} at=${at} tabsRef=${tabsRef} />`}
    ${phone
      ? html`<div class="detail-tabs-viewport" ref=${tabViewportRef}>
          <div class="detail-tabs-track" ref=${tabTrackRef}>
            <div class="detail-tab-page">${activeBody}</div>
            ${peerSlide && peerSlide.key !== activeTabKey && html`<${PeerTabSlot} key=${peerSlide.key} dir=${peerSlide.dir}>${renderPeerTab(peerSlide.key, peerSlide.paneAt)}</${PeerTabSlot}>`}
          </div>
        </div>`
      : activeBody}
  </article>`;
}
