// Writing a ticket: the New ticket sheet and Sent's one-line bar share one
// draft in the store. A ticket lands quietly, and starts an agent only when
// the sheet's own switch asks for it (T-1208).
import { html, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon, Tick } from "./icons.js";
import { PictureBar, pastePictures } from "./notepad.js";
import { DESCRIPTION_MAX_BYTES, PROMPT_MAX_BYTES } from "./store.js";
import { worktreeWords } from "./lists.js";
import { enterSends } from "./viewport.js";
import { shellLine } from "./queue.js";
import { byteCount } from "./fields.js";

// The mark over words that begin with `!` (T-1284): the agent's box runs
// them as a shell command, so the page says so before the send, as the
// TUI's ask field draws its red `!` (T-1211).
export function ShellNote({ id, text }) {
  return html`<p id=${id} class="shell-note" role="status" hidden=${!shellLine(text)}>
    <b aria-hidden="true">!</b><span>Shell command · runs as typed, the agent reads its output</span></p>`;
}

// Where the ticket is going, and how it gets there from here (T-497): live,
// through the relay's mailbox while the terminal is away, or kept in this
// browser until there is a connection. Pictures go up live only, so a
// pictured ticket waits in this browser for the terminal (T-705).
function destination(store, pictured) {
  if (store.live && store.canSend)
    return { link: "live", icon: "terminal", text: "Your terminal is live, so it lands right away.",
      note: "It lands on your board in a moment." };
  if (pictured && store.canSend)
    return { link: "held", icon: "moon",
      text: `${store.noSignal ? "No connection" : "Your terminal is out of reach"}. Pictures go up only while ${store.noSignal ? "this page is connected" : "it is live"}, so this ticket waits in this page.`,
      note: `Keep this page open. It goes out ${store.whenBack}.` };
  if (store.collects && (store.link === "nonet" || store.link === "relay"))
    return { link: "held", icon: "wifiOff",
      text: store.link === "nonet"
        ? "No connection. It stays in this browser and goes out when you’re back online."
        : "The relay is out of reach. It stays in this browser and goes out when the relay is back.",
      note: "Saved in this browser. It goes out by itself." };
  if (store.collects)
    return { link: "away", icon: "moon",
      text: "Your terminal is out of reach. It waits at the relay, sealed, and lands when the terminal is back.",
      note: "You can edit or unsend it until it lands." };
  if (store.live)
    return { link: "old", icon: "shield",
      text: "This terminal’s mesimon is too old to take tickets from here. Update it in mesimon on your machine.",
      note: "Sending needs a newer mesimon." };
  return { link: "old", icon: "moon",
    text: "Your terminal is out of reach, and when it was last live its mesimon kept no tickets for later. Update it, then open this page while it’s live.",
    note: "Sending needs your terminal." };
}

// Even a fast reply can leave the opposite edit or a new button under
// the second tap. Keep the pressed choice unavailable for one double tap.
export function useTapPause() {
  const [paused, setPaused] = useState(false);
  const timer = useRef();
  useLayoutEffect(() => () => clearTimeout(timer.current), []);
  return [paused, (choice = true) => {
    clearTimeout(timer.current);
    setPaused(choice);
    timer.current = setTimeout(() => setPaused(false), 500);
  }];
}

// The board's tags as pressable chips, a row per group: the New ticket
// sheet's and the column-and-tags sheet's (T-530).
function TagChoices({ allowed, worn, onToggle, disabled = false, paused }) {
  const groups = [];
  // A tag the ticket wears that the host no longer offers is still shown
  // (T-1219): the sheet is where every tag of the ticket can be read.
  const shown = [...allowed, ...worn.filter((t) => !allowed.some((a) => a.group === t.group && a.name === t.name))];
  for (const tag of shown) {
    const group = groups.find((g) => g.group === tag.group);
    if (group) group.tags.push(tag);
    else groups.push({ group: tag.group, tags: [tag] });
  }
  if (!groups.length) return null;
  return html`<fieldset class="choices" disabled=${disabled}>
    <legend>Tags <span class="muted">· one per group</span></legend>
    ${groups.map((g) => html`<div class="choice-row" key=${g.group} role="group" aria-label=${`Tag group ${g.group}`}>
      ${g.tags.map((tag) => {
        const on = worn.some((t) => t.group === tag.group && t.name === tag.name);
        return html`<button data-press=${JSON.stringify(["tag",tag.group,tag.name,on])} type="button" key=${`${tag.name}:${on}`} class=${`tag-chip tint-${tag.tint}`} aria-pressed=${String(on)}
          disabled=${paused?.group === tag.group && paused.name === tag.name}
          onClick=${() => onToggle(tag)}><span class="tag-dot" aria-hidden="true"></span><span>${tag.name}</span></button>`;
      })}
    </div>`)}
  </fieldset>`;
}

export function NewTicket({ store }) {
  const ref = useRef();
  // Where the cursor was last left in the details, which a picked picture
  // goes to (T-670); none yet, and it goes at the end.
  const caret = useRef();
  const draft = store.draft();
  const board = store.board;
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (draft.open && board && !dialog.open) dialog.showModal();
    if ((!draft.open || !board) && dialog.open) dialog.close();
  });
  if (!board) return html`<dialog id="new-ticket-sheet" class="compose" ref=${ref}></dialog>`;
  const dest = destination(store, draft.pictures.length > 0);
  const busy = !!draft.sending || draft.reading > 0;
  const ready = store.canSend && !!draft.title.trim() && !busy;
  const about = board.columnDescriptions[draft.column];
  const mark = (e) => {
    caret.current = e.currentTarget.selectionStart;
  };
  const addPictures = (files, at) => store.addTicketPictures(files, at);
  const oversize = byteCount(draft.description) > DESCRIPTION_MAX_BYTES;
  return html`<dialog id="new-ticket-sheet" class="compose" ref=${ref} aria-labelledby="new-ticket-heading" data-acts-on=${JSON.stringify(["new-ticket", draft.replaces])}
      onCancel=${(e) => {
        e.preventDefault();
        store.closeComposer();
      }}
      onClose=${() => store.closeComposer()}
      onClick=${(e) => {
        if (e.target === e.currentTarget) store.closeComposer();
      }}>
    <form class="compose-form" onSubmit=${(e) => {
      e.preventDefault();
      store.sendTicket();
    }}>
      <header class="compose-head">
        <button type="button" class="btn btn-quiet" onClick=${() => store.closeComposer()}>Cancel</button>
        <h2 id="new-ticket-heading">${draft.replaces ? "Edit ticket" : "New ticket"}</h2>
        <button type="submit" class="btn btn-quiet compose-send-top" data-press="send-top" disabled=${!ready}>Send</button>
      </header>
      <div class="compose-body">
        ${(dest.link !== "live" || store.boardRows.filter((b) => !b.revoked).length > 1) && html`<p class="compose-dest" data-link=${dest.link}>
          <${Icon} name=${dest.icon} size=${16} />
          <span><strong>To ${board.title || "your board"}.</strong> ${dest.text}</span>
        </p>`}
        <label class="field">Title<input id="new-title" type="text" dir="auto" maxlength="500" autocomplete="off"
          enterkeyhint="send" required autofocus placeholder="What needs doing?" value=${draft.title}
          readOnly=${!!draft.sending} onInput=${(e) => store.setComposer("title", e.currentTarget.value)} /></label>
        <label class="field"><span>Details <span class="muted">(optional)</span></span><textarea id="new-description"
          rows="4" dir="auto" placeholder="Details, links, what done looks like. Markdown works." value=${draft.description}
          aria-invalid=${String(oversize)} readOnly=${!!draft.sending} onClick=${mark} onKeyUp=${mark} onSelect=${mark}
          onInput=${(e) => {
            mark(e);
            store.setComposer("description", e.currentTarget.value);
          }}
          onPaste=${(e) => pastePictures(e, store.offersTicketPictures, addPictures, caret)}
          onKeyDown=${(e) => {
            if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.isComposing) {
              e.preventDefault();
              e.currentTarget.form.requestSubmit();
            }
          }}></textarea></label>
        ${oversize && html`<p class="compose-error">Details must fit in 32 KiB.</p>`}
        <${PictureBar} id="new-picture" can=${store.offersTicketPictures} draft=${draft} caret=${caret}
          onAdd=${addPictures} onRemove=${(n) => store.removeTicketPicture(n)} />
        <fieldset class="choices">
          <legend>Column</legend>
          <div class="choice-row">${board.open().map((column) => html`<label class="choice" key=${column}>
            <input type="radio" name="new-column" data-press=${"column:" + column} value=${column} checked=${column === draft.column}
              onChange=${() => store.setComposer("column", column)} /><span>${column}</span></label>`)}</div>
          ${about && html`<p class="field-note" dir="auto">${about}</p>`}
        </fieldset>
        <${TagChoices} allowed=${board.allowedTags} worn=${draft.tags} onToggle=${(tag) => store.toggleTag(tag)} />
        ${store.canStart && !draft.replaces && html`<div class="set-list"><label class="set-row">
          <span class="set-icon"><${Icon} name="play" size=${15} /></span>
          <span class="set-label">Start an agent now<small>It starts on the ticket once it lands.</small></span>
          <input id="new-start" type="checkbox" role="switch" checked=${!!draft.start}
            onChange=${(e) => store.setComposerStart(e.currentTarget.checked)} /></label></div>`}
      </div>
      <footer class="compose-foot">
        ${draft.sending && html`<p class="note-sending" role="status"><${Tick} state="clock" /><span>${draft.sending}</span></p>`}
        ${draft.waiting && html`<p id="ticket-waiting" class="note-sending" role="status"><${Tick} state="clock" /><span>${store.noSignal ? "Waiting to send." : "Waiting for your terminal."}</span></p>`}
        ${draft.error && html`<p class="compose-error" role="alert">${draft.error}</p>`}
        <button id="send-ticket" data-press="send-ticket" type="submit" class="btn btn-pri compose-send" disabled=${!ready}>
          <${Icon} name="send" size=${18} /><span>Send ticket</span></button>
        <p class="compose-note">${dest.note}</p>
      </footer>
    </form>
  </dialog>`;
}

// Sent's own composer, a message bar: a title and a column, and the sheet
// one tap away for details and tags.
export function QuickNew({ store }) {
  const board = store.board;
  if (!board) return null;
  const draft = store.draft();
  const extras = !!draft.description.trim() || draft.tags.length > 0 || draft.pictures.length > 0;
  const ready = store.canSend && !!draft.title.trim() && !draft.sending && !draft.reading;
  return html`<form id="quick-new" class="quick-new" onSubmit=${(e) => {
    e.preventDefault();
    store.sendTicket();
  }}>
    <label class="quick-column"><span class="sr-only">Column</span>
      <select id="quick-column" value=${draft.column} onChange=${(e) => store.setComposer("column", e.currentTarget.value)}>
        ${board.open().map((column) => html`<option key=${column} value=${column}>${column}</option>`)}
      </select></label>
    <label class="quick-title"><span class="sr-only">New ticket title</span>
      <input id="quick-title" type="text" dir="auto" maxlength="500" autocomplete="off" enterkeyhint="send"
        placeholder="New ticket…" value=${draft.title}
        onInput=${(e) => store.setComposer("title", e.currentTarget.value)} /></label>
    <button id="quick-more" type="button" class="icon-btn quick-more" data-extras=${String(extras)}
      aria-label=${extras ? "More options, details or tags set" : "More options"} onClick=${() => store.openComposer()}>
      <${Icon} name="sliders" size=${20} /></button>
    <button id="quick-send" type="submit" class="send" aria-label="Send ticket" disabled=${!ready}>
      <${Icon} name="up" size=${20} width=${2.2} /></button>
    ${draft.error && !draft.open && html`<p class="quick-error" role="alert">${draft.error}</p>`}
    ${draft.waiting && !draft.open && html`<p class="quick-waiting" role="status">${store.noSignal ? `Waiting to send: it goes out ${store.whenBack}.` : "Waiting for your terminal: it goes out when the terminal is back."}</p>`}
  </form>`;
}

// The agent tiers a start may pick (T-643), as the desk's `^r` cycles them:
// a row of choices like the column's, and the picked one's launch in words.
function TierChoices({ tiers, picked, onPick }) {
  if (!tiers.length) return null;
  const about = tiers.find((t) => t.id === picked)?.summary;
  return html`<fieldset class="choices">
    <legend>Agent tier</legend>
    <div class="choice-row">${tiers.map((tier) => html`<label class="choice" key=${tier.id}>
      <input type="radio" name="start-tier" data-press=${"tier:" + tier.id} value=${tier.id} checked=${tier.id === picked}
        onChange=${() => onPick(tier.id)} /><span>${tier.name}</span></label>`)}</div>
    ${about && html`<p class="field-note">${about}</p>`}
  </fieldset>`;
}

// The first turn's words (T-510): the desk's Shift+Enter field as a sheet.
// Blank, an empty seat starts on the ticket's title and description and a
// parked agent wakes with nothing to say; the host picks the provider.
export function StartSheet({ store }) {
  const ref = useRef();
  const ask = store.startAsk;
  const ticket = ask && store.board?.tickets.find((t) => t.id === ask.ticket);
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (ask && ticket && !dialog.open) dialog.showModal();
    if ((!ask || !ticket) && dialog.open) dialog.close();
  });
  if (!ask || !ticket) return html`<dialog id="start-sheet" class="compose" ref=${ref}></dialog>`;
  const changed = !store.pinned(ask.entry, ticket);
  const asleep = ticket.agent?.state === "sleeping";
  // Over a stopped agent (T-1219) a start is a fresh one: its conversation
  // stays behind, for Resume while nothing new runs.
  const fresh = store.stopped(ticket);
  const words = !!ask.text.trim();
  const tiers = store.tierChoices(ticket);
  return html`<dialog id="start-sheet" class="compose" ref=${ref} aria-labelledby="start-heading" data-acts-on=${JSON.stringify(["start", ask.ticket, ticket.agent?.session])}
      onCancel=${(e) => {
        e.preventDefault();
        store.closeStart();
      }}
      onClose=${() => store.closeStart()}
      onClick=${(e) => {
        if (e.target === e.currentTarget) store.closeStart();
      }}>
    <form class="compose-form" onSubmit=${(e) => {
      e.preventDefault();
      store.confirmStart();
    }}>
      <header class="compose-head">
        <button type="button" class="btn btn-quiet" onClick=${() => store.closeStart()}>Cancel</button>
        <h2 id="start-heading">${asleep ? "Wake agent" : fresh ? "Start fresh" : "Start agent"} · ${ticket.key}</h2>
        <span></span>
      </header>
      <div class="compose-body">
        <p class="start-title" dir="auto">${ticket.title}</p>
        <label class="field"><span>First prompt <span class="muted">(optional)</span></span><textarea id="start-prompt"
          rows="4" dir="auto" maxlength=${PROMPT_MAX_BYTES} autofocus data-shell=${String(shellLine(ask.text))}
          placeholder=${asleep ? "What to say when it wakes." : "What to do first. Empty sends the title and details."}
          value=${ask.text} onInput=${(e) => store.setStartText(e.currentTarget.value)}
          onKeyDown=${(e) => {
            if (enterSends(e)) {
              e.preventDefault();
              e.currentTarget.form.requestSubmit();
            }
          }}></textarea></label>
        ${changed && html`<p class="field-note">The session changed. Copy your words before closing.</p>`}
        <${ShellNote} id="start-shell" text=${ask.text} />
        ${fresh && html`<p class="field-note start-fresh-note">A new agent, with a new conversation. ${ticket.agent.provider}’s last conversation is left behind: Resume, not this, picks it up.</p>`}
        <p class="field-note">${asleep
          ? "Empty wakes it and says nothing."
          : `Empty starts it on the ticket’s title and details.${tiers.length ? "" : " Your terminal picks the provider."}`}</p>
        <${TierChoices} tiers=${tiers} picked=${ask.tier} onPick=${(tier) => store.setStartTier(tier)} />
      </div>
      <footer class="compose-foot">
        <button id="start-send" disabled=${changed} data-press=${asleep ? "wake" : fresh ? "fresh" : "start"} type="submit" class="btn btn-pri compose-send">
          <${Icon} name="play" size=${18} /><span>${asleep ? (words ? "Wake with these words" : "Wake agent") : words ? "Start with these words" : "Start on the title"}</span></button>
      </footer>
    </form>
  </dialog>`;
}

// Before the first message to an agent while the terminal is away (T-881):
// where the words wait, when they reach the agent, and that they can be
// taken back until then. Said once in this browser.
export function AwaySheet({ store }) {
  const ref = useRef();
  const ask = store.awayAsk;
  const ticket = ask && store.board?.current;
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (ask && ticket && !dialog.open) dialog.showModal();
    if ((!ask || !ticket) && dialog.open) dialog.close();
  });
  if (!ask || !ticket?.agent) return html`<dialog id="away-sheet" class="compose" ref=${ref}></dialog>`;
  const who = ticket.agent.provider;
  return html`<dialog id="away-sheet" class="compose" ref=${ref} aria-labelledby="away-heading" data-acts-on=${JSON.stringify(["away", ask.ticket, ticket.agent.session])}
      onCancel=${(e) => {
        e.preventDefault();
        store.closeAway();
      }}
      onClose=${() => store.closeAway()}
      onClick=${(e) => {
        if (e.target === e.currentTarget) store.closeAway();
      }}>
    <form class="compose-form" onSubmit=${(e) => {
      e.preventDefault();
      store.confirmAway();
    }}>
      <header class="compose-head">
        <button type="button" class="btn btn-quiet" onClick=${() => store.closeAway()}>Cancel</button>
        <h2 id="away-heading">${store.noSignal ? "You’re offline" : "Your terminal is out of reach"}</h2>
        <span></span>
      </header>
      <div class="compose-body">
        <p>Your message can wait for it, sealed so only your terminal can read it.</p>
        <ol class="away-steps">
          <li><${Icon} name="lock" size=${16} /><span>Now it waits in this browser, then at the relay.</span></li>
          <li><${Icon} name="terminal" size=${16} /><span>When your terminal is back, it is queued for ${who} on ${ticket.key}.</span></li>
          <li><${Icon} name="hourglass" size=${16} /><span>${who} reads it once its turn ends, as Queue does.</span></li>
        </ol>
        <p class="field-note">You can take it back until your terminal has it. If ${who} is gone by then, the words come back here.</p>
      </div>
      <footer class="compose-foot">
        <button id="away-send" data-press="queue" type="submit" class="btn btn-pri compose-send">
          <${Icon} name="moon" size=${18} /><span>Queue for later</span></button>
      </footer>
    </form>
  </dialog>`;
}

// Where a ticket's next agent works (T-642), the TUI's Shift+Tab: its own
// worktree or the shared checkout, open until an agent stands in it or its
// worktree is cut, and then said rather than offered.
function WorkspaceChoice({ store, ticket, pre = "card" }) {
  const ws = ticket.workspace;
  if (!ws || !store.canEdit("workspace")) return null;
  const worktree = ws.kind === "worktree";
  const note = ws.open
    ? worktree
      ? "Its worktree is cut when its agent starts."
      : "Its agent works in your main checkout."
    : ws.branch
      ? "Its worktree is cut, so this stays."
      : worktree && ticket.detail_omitted
        ? "This ticket’s workspace is locked."
        : "Its agent is running there, so this stays.";
  const pick = (to) => store.setWorkspace(ticket.id, to);
  return html`<fieldset id=${`${pre}-workspace`} class="choices" disabled=${!ws.open}>
    <legend>Workspace</legend>
    <div class="choice-row">
      <label class="choice"><input type="radio" name=${`${pre}-workspace`} value="shared" data-press="shared" checked=${!worktree}
        onChange=${() => pick(false)} /><span>Shared checkout</span></label>
      <label class="choice"><input type="radio" name=${`${pre}-workspace`} value="worktree" data-press="worktree" checked=${worktree}
        onChange=${() => pick(true)} /><span>Own worktree</span></label>
    </div>
    <p class="field-note">${note}</p>
  </fieldset>`;
}

// Whether the sheet offers to park this ticket's agent (T-1090), the
// board's `x`: only an agent that is not running, which the host's sleep
// gate takes (an idle one, or one stopped on a limit).
const PARKS = ["idle", "rate limited"];
export const parksAgent = (store, ticket) => store.canEdit("park") && PARKS.includes(ticket?.agent?.state);

// The crown (T-1182), the board's `^o`: on this ticket, or off it while it
// wears it. One ticket wears it, so the note names the one it would leave.
function CrownChoice({ store, ticket, pre = "card", phone }) {
  if (!store.canEdit("crown")) return null;
  const holder = !ticket.crown && store.board.tickets.find((t) => t.crown);
  // The card's sheet offers no move of a crown another ticket wears (T-1600);
  // the ticket page's Details keeps it, naming the one it would leave.
  if (holder && pre === "card") return null;
  const noPlaybook = !ticket.crown && store.board.hasCrownDocs === false;
  return html`<div class="card-crown">
    <button id=${`${pre}-crown`} data-press=${JSON.stringify(["crown", ticket.crown ? "off" : holder?.id || "on"])} key=${ticket.crown ? "off" : holder?.id || "on"} type="button" class="btn btn-quiet" disabled=${store.editWaiting(ticket, "crown")}
      onClick=${() => store.crownTicket(ticket.id, !ticket.crown)}><${Icon} name="crown" size=${16} width=${2.2} /><span>${ticket.crown ? "Take the crown off" : "Wear the crown"}</span>${phone && html`<${Icon} name="chevronRight" size=${18} />`}</button>
    ${holder && html`<p class="field-note">${holder.key} wears it now. This moves it here.</p>`}
    ${noPlaybook && html`<p class="field-note">No CROWN.md yet — basic board rules only until you add a playbook at the desk.</p>`}
  </div>`;
}

// Park the agent (T-1090): its pane closes and its conversation is kept,
// and the ticket page's start field wakes it. A working agent offers no
// park; it waits for its turn to end, as at the desk.
function ParkChoice({ store, ticket, pre = "card", phone }) {
  const [paused, pause] = useTapPause();
  const waiting = paused || store.editWaiting(ticket, "park");
  // Keep Park's place above Crown even after the optimistic sleep.
  const parking = waiting && ticket.agent?.state === "sleeping" && store.canEdit("park");
  if (!parking && !parksAgent(store, ticket)) return null;
  return html`<div class="card-archive">
    <button id=${`${pre}-park`} type="button" class="btn btn-quiet" disabled=${waiting}
      onClick=${() => { pause(); store.parkAgent(ticket.id); }}>
      ${phone ? html`<span class="park-icon" aria-hidden="true"></span>` : html`<${Icon} name="moon" size=${16} />`}
      <span>Park ${phone ? "the agent" : ticket.agent.provider}</span></button>
  </div>`;
}

// Into the archive (T-737), the board's `a a`: off the board until the
// toast's Restore, or the desk's, brings it back. An awake agent holds it
// on the board, as at the desk; an idle one is parked first (T-1090).
function ArchiveChoice({ store, ticket, pre = "card", phone }) {
  const [confirming, setConfirming] = useState(false);
  const [paused, pause] = useTapPause();
  const group = useRef();
  const live = store.canEdit("archive");
  const awake = !!ticket.agent && ticket.agent.state !== "sleeping";
  // A confirmation belongs to the live ticket and the surface that opened it.
  useLayoutEffect(() => setConfirming(false),
    [ticket.id, ticket.agent?.session, store.connection, live, awake, store.detailOpen, store.cardSheet]);
  const armed = live && confirming && !awake;
  // At the bottom of a short phone the question can push both buttons
  // below the fold. Reveal the group once, when the question opens.
  useLayoutEffect(() => {
    if (phone && armed) group.current.scrollIntoView({ block: "nearest" });
  }, [phone, armed]);
  if (!live) return null;
  const why = parksAgent(store, ticket) ? "Its agent is awake. Park it first." : "Its agent is awake. Archive it once the agent sleeps.";
  return html`<div ref=${group} class=${armed ? "card-archive archive-confirm" : "card-archive"} role="group"
      aria-labelledby=${armed ? `${pre}-archive-question` : undefined}>
    ${armed && html`<p id=${`${pre}-archive-question`}>Archive ${ticket.key}?</p>`}
    <button data-press=${armed ? "archive-cancel" : "archive-ask"} id=${`${pre}-archive`} type="button" class="btn btn-quiet" disabled=${awake}
      onClick=${() => { if (!armed) pause(); setConfirming(!armed); }}>
      ${!armed && html`<${Icon} name=${phone ? "leave" : "archive"} size=${16} />`}<span>${armed ? "Cancel" : phone ? "Archive this ticket" : "Archive"}</span></button>
    ${armed && html`<button data-press="archive-confirm" type="button" class="btn" key=${paused} disabled=${paused} onClick=${() => store.archiveTicket(ticket.id)}>Archive ticket</button>`}
    ${awake && html`<p class="field-note">${why}</p>`}
  </div>`;
}

// Where the ticket's code lives once its worktree is cut (T-642), the TUI
// page's branch row: the branch, then what it waits on or what is wrong.
// Since T-701 it is in the sheet the ticket's line opens, under the line's
// glyph.
function WorkspaceLine({ ticket, pre = "card" }) {
  const ws = ticket?.workspace;
  if (!ws?.branch) return null;
  const words = worktreeWords(ws);
  const tone = ["error", "conflict"].includes(ws.state) ? " wt-err" : ["ahead", "behind"].includes(ws.state) ? " wt-ready" : "";
  return html`<p id=${pre === "card" ? "workspace-line" : `${pre}-workspace-line`} class="workspace-line">
    <${Icon} name="branch" size=${14} width=${2.2} />
    <span class="workspace-branch" title=${ws.branch}>${ws.branch}</span>
    ${words && html`<span class=${`workspace-state${tone}`}>${words}</span>`}
  </p>`;
}

// A snapshot can replace the session without replacing the pressed node.
// The sheet, Details and Rename's Save all use the app's pointer guard.
export const editScope = (store, ticket) =>
  JSON.stringify(["edit", store.active?.pin.board, ticket.id, ticket.agent?.session]);

// A phone row opens the same controls as the card sheet. Keep separate
// names for the pane and the sheet when both are mounted.
function CardBody({ store, ticket, pre = "card", phone, facts, shin, saved }) {
  const [pausedTag, pauseTag] = useTapPause();
  const board = store.board;
  const about = board.columnDescriptions[ticket.column];
  const columns = html`
    <fieldset class="choices" disabled=${!store.canEdit("move")}>
      <legend>Column</legend>
      <div class="choice-row">${board.columns.map((column) => html`<label class="choice" key=${column}>
        <input type="radio" name=${`${pre}-column`} data-press=${"column:" + column} value=${column} checked=${column === ticket.column}
          onChange=${() => store.moveTicket(ticket.id, column)} /><span>${column}</span></label>`)}</div>
      ${about && html`<p class="field-note" dir="auto">${about}</p>`}
    </fieldset>`;
  const tags = html`
    <${TagChoices} allowed=${board.allowedTags} worn=${ticket.tags || []} paused=${pausedTag}
      disabled=${!store.canEdit("tag") || store.editWaiting(ticket, "tag")}
      onToggle=${(tag) => { pauseTag(tag); store.toggleTicketTag(ticket.id, tag); }} />`;
  const workspace = html`<${WorkspaceChoice} store=${store} ticket=${ticket} pre=${pre} />`;
  const crown = html`<${CrownChoice} store=${store} ticket=${ticket} pre=${pre} phone=${phone} />`;
  const park = html`<${ParkChoice} store=${store} ticket=${ticket} pre=${pre} phone=${phone} />`;
  const archive = html`<${ArchiveChoice} store=${store} ticket=${ticket} pre=${pre} phone=${phone} />`;
  if (!phone) return html`<${WorkspaceLine} ticket=${ticket} pre=${pre} />
    ${columns}${tags}${workspace}${crown}${park}${archive}`;

  const row = (name, value, choices) => {
    const label = html`<span>${name}</span><span><bdi>${value}</bdi></span>`;
    return choices
      ? html`<details><summary class="detail-row">${label}</summary>${choices}</details>`
      : html`<div class="detail-row">${label}</div>`;
  };
  const ws = ticket.workspace;
  const computer = store.routeOf(ticket.id, ticket)?.name || (store.cluster.size === 1 && store.cluster.host(store.active.pin.board)?.name);
  const tier = facts.find(([key]) => key === "Tier");
  return html`
    <div class="detail-group">
      ${store.canEdit("rename") && html`<button id="details-rename" type="button" class="detail-row" disabled=${saved || !!store.renaming || store.editWaiting(ticket, "rename")}
        onClick=${() => store.startRename()}>Rename<${Icon} name="chevronRight" size=${18} /></button>`}
      ${row("Column", ticket.column, store.canEdit("move") && columns)}
      ${row("Tags", ticket.tags?.length ? html`<span class="detail-tags">${ticket.tags.map((t, i) => html`${i > 0 && html`<span class="sr-only">, </span>`}<span class=${`tag tint-${t.tint}`} key=${`${t.group}:${t.name}`}>${t.name}</span>`)}</span>` : "none", store.canEdit("tag") && (board.allowedTags.length || ticket.tags?.length) && tags)}
      ${ws && row("Workspace", ws.kind, store.canEdit("workspace") && workspace)}
      ${ws?.branch && row("Branch", [ws.branch, worktreeWords(ws)].filter(Boolean).join(" · "))}
      ${computer && row("Computer", computer)}
      ${tier && row(...tier)}
    </div>
    <div class="detail-group detail-actions">${park}${crown}${archive}</div>
    <div id="details-facts" class="detail-group">
      ${facts.filter(f => f !== tier).map(([name, value]) => row(name, name === "Agent" ? html`${shin}${value}` : value))}
    </div>`;
}

export function DetailsPane({ store, ticket, facts, phone, shin, saved }) {
  return html`<form id="details-pane" class="details-pane" data-acts-on=${editScope(store, ticket)} onSubmit=${(e) => e.preventDefault()}>
    ${!phone && facts.length > 0 && html`<dl id="details-facts" class="details-facts">${facts.map(([name, value]) =>
      html`<dt key=${name}>${name}</dt><dd dir="auto">${value}</dd>`)}</dl>`}
    <${CardBody} store=${store} ticket=${ticket} pre="details" phone=${phone} facts=${facts} shin=${shin} saved=${saved} />
    ${store.editError && html`<p class="compose-error" role="alert">${store.editError}</p>`}
  </form>`;
}

// A ticket's column and tags (T-530), opened from the ticket page's line:
// each press goes to the board as it is made, as the board's own keys do,
// and Done closes the sheet. Only the board's own tags are offered. Its
// foot puts the crown on or off (T-1182), parks an idle agent (T-1090) and
// archives the ticket (T-737).
export function CardSheet({ store }) {
  const ref = useRef();
  const board = store.board;
  const current = store.currentTicket;
  const ticket = store.cardSheet && (current?.id === store.cardSheet
    ? current : board?.tickets.find((t) => t.id === store.cardSheet));
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (ticket && !dialog.open) dialog.showModal();
    if (!ticket && dialog.open) dialog.close();
  });
  if (!ticket) return html`<dialog id="card-sheet" class="compose" ref=${ref}></dialog>`;
  return html`<dialog id="card-sheet" class="compose" ref=${ref} aria-labelledby="card-heading" data-acts-on=${editScope(store, ticket)}
      onCancel=${(e) => {
        e.preventDefault();
        store.closeCardSheet();
      }}
      onClose=${() => store.closeCardSheet()}
      onClick=${(e) => {
        if (e.target === e.currentTarget) store.closeCardSheet();
      }}>
    <div class="compose-form">
      <header class="compose-head">
        <span></span>
        <h2 id="card-heading">${ticket.key}</h2>
        <button id="card-done" type="button" class="btn btn-quiet compose-send-top" onClick=${() => store.closeCardSheet()}>Done</button>
      </header>
      <div class="compose-body">
        <p class="start-title" dir="auto">${ticket.title}</p>
        <${CardBody} store=${store} ticket=${ticket} />
      </div>
      ${store.editError && html`<footer class="compose-foot"><p class="compose-error" role="alert">${store.editError}</p></footer>`}
    </div>
  </dialog>`;
}
