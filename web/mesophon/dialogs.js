// Structured host dialogs. Payloads come from the daemon and render as text
// nodes, never HTML. Native outcomes remain the host's to observe.
import { html, useEffect, useLayoutEffect, useRef, useState } from "./html.js";
import { Icon } from "./icons.js";
import { Markdown } from "./markdown.js";
import { harnessName } from "./queue.js";
import { answerBusy, forCard, cardKey, permissionClosed } from "./sessions.js";
import { ANSWER_MAX_BYTES, ByteCount, answerLines, noteLimit, LineField, oneLine, overBytes } from "./fields.js";

export const DIALOG_OMITTED = "This dialog is too large to show here. Use the ticket’s Terminal tab to answer.";

// Words an earlier answer typed are still in the dialog's field (T-2106): the
// host answers nothing there until it is empty.
export const TEXT_LEFT = "Finish this one at your computer.";

// What a card's answer buttons act on, for the press guard: this session at
// this card. A card replaced under a finger drops the press.
export const actsOn = (kind, ticket, card, agent = ticket?.agent) =>
  JSON.stringify([kind, ticket?.id, agent?.session, cardKey(card)]);

// The single-choice question a card answers in place, one tap an answer.
export const answerable = (dialog) =>
  dialog?.kind === "questions" && dialog.questions.length === 1 && !dialog.questions[0].multiSelect;

// A dialog the host's walk was measured for (T-571): up to four questions,
// no two reading alike, since the host tells them apart by their words.
export const measured = (dialog) => {
  if (dialog?.kind !== "questions") return false;
  const words = dialog.questions.map((q) => String(q.question).replace(/\s+/g, ""));
  return words.length >= 1 && words.length <= 4 && !words.includes("") && new Set(words).size === words.length;
};

// The form's state for one dialog (T-571): per question the options picked,
// in the order they were, and the words typed. A new card starts afresh.
export function dialogForm(entry, dialog) {
  if (entry.dialogForm?.card !== cardKey(dialog))
    entry.dialogForm = {
      card: cardKey(dialog),
      picks: dialog.questions.map(() => []),
      texts: dialog.questions.map(() => ""),
    };
  return entry.dialogForm;
}

// The answer the form holds: per question its words when any are typed, else
// its ticked options (several) or its picked option (one). `null` until every
// question has one.
export function formAnswers(dialog, form) {
  const answers = dialog.questions.map((question, i) => {
    const text = (form?.texts?.[i] || "").trim();
    if (text) return { answer: "text", text };
    const picks = form?.picks?.[i] || [];
    if (!picks.length) return null;
    return question.multiSelect
      ? { answer: "choices", indices: [...picks].sort((a, b) => a - b) }
      : { answer: "choice", index: picks[0] };
  });
  return answers.every(Boolean) ? answers : null;
}

// The option this page answered with (T-1219), marked on its card until the
// dialog is gone.
export const pickedOption = (entry, dialog, index) =>
  !!entry?.answer?.pick && entry.answer.pick.card === cardKey(dialog) && entry.answer.pick.index === index;
// One choice of a question, on the ticket page (`prefix` "att") and on an
// Inbox card ("need"): its label, the mark on the one picked, and its
// description, which the button is described by.
export function optionButton(entry, dialog, option, index, prefix, disabled, onPick) {
  const described = option.description ? `${prefix}-${dialog.request}-${index}` : undefined;
  const picked = pickedOption(entry, dialog, index);
  return html`<button data-press=${"choice:" + index} type="button" class=${`option${picked ? " option-picked" : ""}`} disabled=${disabled} aria-label=${option.label} aria-describedby=${described}
    aria-pressed=${picked ? "true" : undefined} onClick=${onPick}>
    <span class="option-label">${option.label}${picked && html`<${Icon} name="check" size=${15} width=${2.4} />`}</span>
    ${described && html`<span class="option-desc" id=${described}>${option.description}</span>`}
  </button>`;
}

// The whole request, for the ticket page (T-1208): a command as it would
// run, then every other field (T-1218), so nothing the approval covers is
// left off the card: a Codex command's `cwd` and `reason`, an MCP tool's
// arguments beside its `command`. Each field is its own name and value,
// never one text an agent's words could add a field to; a value that is no
// string carries its kind and is drawn as JSON, so `false` and "false"
// differ.
// In a phone's words (T-1219). A number keeps its kind: drawn, 2 and "2"
// read alike.
const KINDS = { boolean: "yes/no", number: "number" };
const kindOf = (value) =>
  value === null ? "empty" : Array.isArray(value) ? "list" : KINDS[typeof value] || (typeof value === "object" ? "group" : "");
export function requestFields(permission) {
  const input = permission?.input;
  if (!input || typeof input !== "object" || Array.isArray(input))
    return { fields: [{ name: "input", kind: kindOf(input ?? null), value: JSON.stringify(input ?? null, null, 2) }] };
  const commandKey = typeof input.command === "string"
    ? "command"
    : permission?.tool === "run_command" && typeof input.CommandLine === "string"
      ? "CommandLine"
      : undefined;
  const command = commandKey ? input[commandKey] : undefined;
  const fields = Object.entries(input)
    .filter(([name]) => name !== commandKey)
    .map(([name, value]) => typeof value === "string"
      ? { name, kind: "", value }
      : { name, kind: kindOf(value), value: JSON.stringify(value, null, 2) });
  return { ...(command === undefined ? {} : { command }), fields };
}

// What an agy command asks beside its words (T-1924): the board's own line
// over the field agy names it in.
const outsideSandbox = (permission) => permission.tool === "run_command" && permission.input?.BypassSandbox === true;
export const SandboxNote = ({ permission, cls }) =>
  outsideSandbox(permission) ? html`<p class=${cls}>Runs outside agy's sandbox.</p>` : null;

// Each box is a `CodeBox` (T-1219): no field of a permission, on its card or
// its ticket page, is cut short unseen above Approve once.
export function RequestFields({ permission, cls = "attention-code" }) {
  const { command, fields } = requestFields(permission);
  return html`${command !== undefined && html`<${CodeBox} key=${`${cardKey(permission)}:command`} cls=${cls} text=${command} what="command" />`}
    ${fields.length > 0 && html`<dl class="request-fields">${fields.map(({ name, kind, value }) => html`<div class="request-field" key=${name}>
      <dt class="request-name">${name}${kind && html`<span class="request-kind"> · ${kind}</span>`}</dt>
      <dd data-acts-on=${JSON.stringify(["field", name])}><${CodeBox} key=${`${cardKey(permission)}:${name}`} cls=${cls} text=${value} what="field" /></dd>
    </div>`)}</dl>`}`;
}

// Whether the ticket's agent stands on a dialog this page answers on a card
// right now (T-1218): the folder trust, a permission whose remote request
// has not expired, a plan, a question the card answers. Only there does the
// host refuse the Terminal tab's keys; at any other stop they go in.
export function cardAnswers(store, agent, now = Date.now()) {
  if (!agent) return false;
  if (agent.trust) return true;
  if (agent.permission && now < agent.permission.expires_at) return true;
  const dialog = agent.dialog;
  if (!dialog) return false;
  // The host's own test where it says (T-1218): it is per provider, and a
  // Codex batch is the pane's however the page would draw it.
  if (typeof agent.card_answers === "boolean") return agent.card_answers;
  if (dialog.kind === "plan") return true;
  return answerable(dialog) || (measured(dialog) && store.answersWhole);
}

// How long a permission still waits here (T-1208), counted down by the
// second: `9:41 left`, and nothing once it is over (the note says that).
function TimeLeft({ at }) {
  const [, tick] = useState(0);
  useEffect(() => {
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, [at]);
  const left = Math.floor((at - Date.now()) / 1000);
  if (!Number.isFinite(left) || left <= 0) return null;
  const m = Math.floor(left / 60);
  return html`<span class="time-left">${m > 99 ? `${Math.floor(m / 60)}h` : `${m}:${String(left % 60).padStart(2, "0")}`} left</span>`;
}

// Whether the attention section draws anything for this agent: what stands
// between the conversation's rows and its live line (T-1904).
export const drawsAttention = (agent) => !!(agent?.pane_review || agent?.permission || agent?.dialog ||
  agent?.trust || agent?.dialog_omitted || agent?.permission_refusal);

export function Attention({ store, ticket, agent = ticket?.agent, helper = false, entry, live }) {
  const permission = agent?.permission;
  const dialog = agent?.dialog;
  const trust = agent?.trust;
  const omitted = agent?.dialog_omitted;
  const refusal = agent?.permission_refusal;
  const who = helper && agent ? (agent.tier ? `${agent.name} · ${agent.tier}` : agent.name) : "";
  if (agent?.pane_review) return html`<section id="attention" class="attention" aria-label="Plan review"><p class="attention-note">Review in agy's pane.</p></section>`;
  if (!drawsAttention(agent)) return html`<section id="attention" hidden></section>`;
  const blocked = helper && store.helperAnswerBlock(ticket, agent);
  const canAnswer = !blocked;
  const features = store.via(ticket.id)?.features;
  // An answer on its way, never a prompt queued for the turn (T-568).
  const busy = answerBusy(entry);
  const off = !live || busy || !canAnswer;
  const send = (body) =>
    canAnswer && store.sendInteraction({ ...body, ticket: ticket.id, session: agent.session }, entry);
  if (trust) {
    if (helper)
      return html`<section id="attention" class="attention" aria-label="Agent needs your answer">
        <h3 class="attention-head"><${Icon} name="shield" size=${18} cls="attn-ink" /><span>Trust this folder · ${who}</span></h3>
        ${trust.folder && html`<${CodeBox} key=${cardKey(trust)} cls="attention-code" text=${trust.folder} what="folder" />`}
        <p class="attention-note">Answer folder trust at your terminal.</p>
      </section>`;
    return html`<${TrustCard} ticket=${ticket} trust=${trust} off=${off} send=${send} />`;
  }
  if (permission) {
    const expired = Date.now() >= permission.expires_at;
    const closed = off || expired || permissionClosed(entry, cardKey(permission));
    return html`<section id="attention" class="attention" aria-label="Agent needs your answer" data-acts-on=${actsOn("permission", ticket, permission, agent)}>
      <h3 class="attention-head"><${Icon} name="shield" size=${18} cls="attn-ink" /><span>${who ? `Permission for ${who}` : "Permission"} · ${permission.tool}</span>
        <${TimeLeft} at=${permission.expires_at} /></h3>
      <${RequestFields} permission=${permission} cls="attention-code" />
      <${SandboxNote} permission=${permission} cls="attention-note" />
      <p class="attention-note">${!canAnswer
        ? blocked
        : expired
          ? "This request expired here: answer it at your terminal."
          : "Here or at the terminal, whichever answers first wins."}</p>
      ${canAnswer && html`<div class="attention-actions">
        <button data-press="deny" type="button" class="btn" disabled=${closed}
          onClick=${() => send({ op: "permission", ...forCard(permission), decision: "deny" })}>Deny</button>
        ${(!helper || (agent.promptable && features?.includes("helper_writes_v1"))) && html`<button id="deny-why" type="button" class="link-press deny-why" disabled=${closed}
          onClick=${() => {
            if (send({ op: "permission", ...forCard(permission), decision: "deny" })) store.sayWhy();
          }}>Deny and say why</button>`}
        <button data-press="allow" type="button" class="btn btn-attn" disabled=${closed}
          onClick=${() => send({ op: "permission", ...forCard(permission), decision: "allow" })}>Approve once</button>
      </div>`}
    </section>`;
  }
  if (refusal || (omitted && !dialog))
    return html`<section id="attention" class="attention" aria-label="Agent needs your answer">
      <p class="attention-note">${refusal || (helper ? "This dialog is too large to show here. Answer it at your terminal." : DIALOG_OMITTED)}</p>
    </section>`;
  const answer = (response, enabled = true) => ({
    disabled: off || !enabled,
    onClick: () => send({ op: "dialog", ...forCard(dialog), response }),
  });
  const held = !!agent.text_left;
  if (dialog.kind === "plan") {
    const artifact = agent.provider === "agy";
    const feedback = () => entry?.dialogDraft?.card === cardKey(dialog) ? entry.dialogDraft.text : "";
    return html`<section id="attention" class="attention" aria-label="Agent needs your answer" data-acts-on=${actsOn("dialog", ticket, dialog, agent)}>
      <h3 class="attention-head"><${Icon} name="file" size=${18} cls="attn-ink" /><span>${who ? `Review plan · ${who}` : "Review plan"}</span></h3>
      <div class="attention-plan"><${Markdown} text=${dialog.markdown} /></div>
      ${canAnswer && artifact && !held && html`<label class="field">Feedback if rejecting<input type="text" maxlength="1000" autocomplete="off"
        value=${feedback()} onInput=${(e) => { entry.dialogDraft = { card: cardKey(dialog), text: e.currentTarget.value }; }} /></label>`}
      ${!canAnswer
        ? html`<p class="attention-note">${blocked}</p>`
        : held
          ? html`<p class="attention-note">${TEXT_LEFT}</p>`
          : html`<div class="attention-actions">
        <button data-press="reject" type="button" class="btn" disabled=${off} onClick=${() => {
          const text = artifact && feedback().trim();
          send({ op: "dialog", ...forCard(dialog), response: text ? { answer: "text", text } : { answer: "reject" } });
        }}>Reject plan</button>
        <button data-press="accept" type="button" class="btn btn-attn" ...${answer({ answer: "accept" })}>Accept plan</button>
      </div>`}
    </section>`;
  }
  // A host that says its card cannot answer this dialog (T-1218) leaves it
  // to the pane: no form, no option that sends.
  const pane = !canAnswer || held || agent.card_answers === false;
  const supported = !pane && answerable(dialog);
  // Offline it is drawn disabled; a live host too old for `answers` leaves
  // the dialog to the pane.
  if (!pane && !supported && measured(dialog) && (!live || features?.includes("dialog_multi")))
    return html`<${QuestionsForm} store=${store} ticket=${ticket} agent=${agent} who=${who} dialog=${dialog} entry=${entry} off=${off} send=${send} />`;
  const draft = entry?.dialogDraft?.card === cardKey(dialog) ? entry.dialogDraft.text : "";
  return html`<section id="attention" class="attention" aria-label="Agent needs your answer" data-acts-on=${actsOn("dialog", ticket, dialog, agent)}>
    ${(dialog.questions || []).map((question) => html`<div class="attention-question">
      <h3 class="attention-head"><${Icon} name="bell" size=${18} cls="attn-ink" /><span>${who ? `${who} · ${question.question}` : question.question}</span></h3>
      <div class="options">
        ${question.options.map((option, index) => {
          const press = answer({ answer: "choice", index }, supported);
          return optionButton(entry, dialog, option, index, "att", press.disabled, press.onClick);
        })}
      </div>
    </div>`)}
    ${supported
      ? html`<label class="field">Your answer<input type="text" maxlength="1000" autocomplete="off" value=${draft}
          onInput=${(e) => {
            entry.dialogDraft = { card: cardKey(dialog), text: e.currentTarget.value };
          }} /></label>
        <div class="attention-actions">
          <button data-press="reject" type="button" class="btn" ...${answer({ answer: "reject" })}>Decline question</button>
          <button data-press="submit" type="button" class="btn btn-attn" disabled=${off}
            onClick=${() => {
              const text = entry?.dialogDraft?.card === cardKey(dialog) ? entry.dialogDraft.text : "";
              if (text.trim()) send({ op: "dialog", ...forCard(dialog), response: { answer: "text", text } });
            }}>Send answer</button>
        </div>`
      : html`<p class="attention-note">${!canAnswer
          ? blocked
          : held
            ? TEXT_LEFT
            : store.takesKeys && !helper
              ? "This card cannot answer it: the Terminal tab’s keys can, or your terminal."
              : "This card cannot answer it: answer it at your terminal."}</p>`}
  </section>`;
}

// The folder trust dialog a harness shows before it starts (T-844), with its
// one answer. The host presses the dialog's own Yes in the pane, the screen
// read before every key, as the person would at the keyboard; the brief
// then goes in by itself. "No, exit" ends the agent and stays the pane's.
function TrustCard({ ticket, trust, off, send }) {
  const harness = harnessName(ticket.agent.provider);
  return html`<section id="attention" class="attention" aria-label="Agent needs your answer" data-acts-on=${actsOn("trust", ticket, trust)}>
    <h3 class="attention-head"><${Icon} name="shield" size=${18} cls="attn-ink" /><span>Trust this folder</span></h3>
    ${trust.folder && html`<${CodeBox} key=${cardKey(trust)} cls="attention-code" text=${trust.folder} what="folder" />`}
    <p class="attention-note">${harness} asks before working in a folder for the first time. Accepting presses Yes in its terminal and it goes on with its brief. To decline, answer there: No ends the agent.</p>
    <div class="attention-actions"><${TrustAccept} trust=${trust} off=${off} send=${send} /></div>
  </section>`;
}

// The one accept of a trust dialog (T-844): the ticket's card and the Now
// list press the same Yes, with the same frame.
export function TrustAccept({ trust, off, send }) {
  return html`<button data-press="trust" type="button" class="btn btn-attn" disabled=${off}
    onClick=${() => send({ op: "dialog", ...forCard(trust), response: { answer: "accept" } })}>Yes, I trust this folder</button>`;
}

// Every question of a batch, or one that takes several choices, answered
// whole (T-571): radios for one choice, ticks for several, words in place of
// either, and one Submit. The host walks the pane's dialog tab by tab and
// presses its own Submit once; the receipt is the agent's hook, as for one
// question. The form keeps what was picked through a retry.
function QuestionsForm({ store, ticket, agent, who, dialog, entry, off, send }) {
  const form = dialogForm(entry, dialog);
  const answers = formAnswers(dialog, form);
  const pick = (q, index) => {
    const picks = form.picks[q];
    if (!dialog.questions[q].multiSelect) form.picks[q] = [index];
    else if (picks.includes(index)) picks.splice(picks.indexOf(index), 1);
    else picks.push(index);
    store.emit();
  };
  const several = dialog.questions.length > 1;
  return html`<section id="attention" class="attention" aria-label="Agent needs your answer" data-acts-on=${actsOn("dialog", ticket, dialog, agent)}>
    ${dialog.questions.map((question, q) => {
      const multi = !!question.multiSelect;
      const head = `att-${dialog.request}-q${q}`;
      const typed = !!form.texts[q].trim();
      return html`<div class="attention-question" data-question=${q}>
        <h3 class="attention-head" id=${head}><${Icon} name="bell" size=${18} cls="attn-ink" /><span dir="auto">${who ? `${who} · ${question.question}` : question.question}</span></h3>
        ${several || multi ? html`<p class="attention-note">${multi ? "Tick any that apply." : "Pick one."}</p>` : null}
        <div class="options" role=${multi ? "group" : "radiogroup"} aria-labelledby=${head}>
          ${question.options.map((option, index) => {
            const described = option.description ? `${head}-${index}` : undefined;
            const on = !typed && form.picks[q].includes(index);
            return html`<button data-press=${`pick:${q}:${index}`} type="button" class="option option-pick" role=${multi ? "checkbox" : "radio"}
              aria-checked=${String(on)} aria-label=${option.label} aria-describedby=${described}
              disabled=${off || typed} onClick=${() => pick(q, index)}>
              <span class="option-mark" aria-hidden="true"></span>
              <span class="option-text">
                <span class="option-label">${option.label}</span>
                ${described && html`<span class="option-desc" id=${described}>${option.description}</span>`}
              </span>
            </button>`;
          })}
        </div>
        <label class="field">${multi ? "Or in your own words, in place of the ticks" : "Or in your own words"}<input type="text"
          maxlength="1000" autocomplete="off" value=${form.texts[q]} disabled=${off}
          onInput=${(e) => {
            form.texts[q] = e.currentTarget.value;
            store.emit();
          }} /></label>
      </div>`;
    })}
    <p class="attention-note">${several
      ? "Every question goes in one Submit, as the terminal sends them."
      : "Your ticks go in one Submit."}</p>
    <div class="attention-actions">
      <button data-press="reject" type="button" class="btn" disabled=${off}
        onClick=${() => send({ op: "dialog", ...forCard(dialog), response: { answer: "reject" } })}>Decline ${several ? "questions" : "question"}</button>
      <button data-press="submit" type="button" class="btn btn-attn" disabled=${off || !answers}
        onClick=${() => answers && send({ op: "dialog", ...forCard(dialog), response: { answer: "answers", answers } })}>Submit ${several ? "answers" : "answer"}</button>
    </div>
  </section>`;
}

// What a person approves is never cut short unseen (T-1219): a box too small
// for its text fades at its foot and says so, and one press shows the whole
// of it, on the card that asks. Measured after each layout and on resize, so
// a larger text size or a turned phone says so too.
export function CodeBox({ text, cls, what = "text", children, measureKey, forceWhole = false, onCutChange }) {
  const box = useRef();
  const [cut, setCut] = useState(false);
  const [userWhole, setWhole] = useState(false);
  const whole = forceWhole || userWhole;
  useLayoutEffect(() => {
    const node = box.current;
    if (!node) return;
    const measure = () => {
      if (node.getClientRects && !node.getClientRects().length) return;
      const nextCut = !whole && node.scrollHeight > node.clientHeight + 1;
      setCut(nextCut);
      onCutChange?.(nextCut);
    };
    measure();
    if (typeof ResizeObserver !== "function") return;
    const watch = new ResizeObserver(measure);
    watch.observe(node);
    return () => watch.disconnect();
  }, [text, whole, measureKey]);
  const state = `${cls}${whole ? " whole" : cut ? " cut" : ""}`;
  // Rows of their own (a diff's cells) go in a block box, never a `pre`.
  const shown = children === undefined
    ? html`<pre ref=${box} class=${state} tabindex=${cut ? "0" : undefined}>${text}</pre>`
    : html`<div ref=${box} class=${state} tabindex=${cut ? "0" : undefined}>${children}</div>`;
  return html`<div class="code-box">
    ${shown}
    ${(cut || (userWhole && !forceWhole)) && html`<button data-press=${"code-more:" + what} type="button" class="code-more" aria-expanded=${String(whole)} onClick=${() => setWhole(!userWhole)}>
      <${Icon} name="chevronDown" size=${14} width=${2.4} cls=${whole ? "flip" : ""} /><span>${whole ? "Show less" : `Only part shown · show the whole ${what}`}</span></button>`}
  </div>`;
}

// A crown's proposed setup change (T-1573 S4, T-1755): on the projecting
// holder with `proposal_decisions_v1`, decided here with TUI parity (Skip/Keep,
// final-row diff gate, action-bound note, armed impact confirmation, Reject
// and Clarify); on older hosts, viewers or other computers, read-only.
export function ProposalSheet({ store }) {
  const ref = useRef();
  const bodyRef = useRef();
  const shown = store.proposalShown;
  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    if (shown && !dialog.open) dialog.showModal();
    if (!shown && dialog.open) dialog.close();
  });
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!shown || !body) return undefined;
    const sg = shown.open?.scrollGroup;
    if (sg) {
      const target = [...body.querySelectorAll("[data-group-key]")].find((el) => el.dataset.groupKey === sg.key);
      if (target) {
        const bodyRect = body.getBoundingClientRect();
        const targetRect = target.getBoundingClientRect();
        body.scrollTop = Math.max(0, body.scrollTop + (targetRect.top - bodyRect.top));
        shown.open.scrollGroup = undefined;
      }
    }
    store.checkProposalDiffsVisible(body);
    if (typeof ResizeObserver !== "function") return undefined;
    const watch = new ResizeObserver(() => store.checkProposalDiffsVisible(body));
    watch.observe(body);
    return () => watch.disconnect();
  });
  if (!shown) return html`<dialog id="proposal-sheet" class="compose" ref=${ref}></dialog>`;
  const { open, read, row, ticket } = shown;
  const sheet = read?.sheet;
  // As the hand's own head names it: "claude raised a hand".
  const provider = row.asker || ticket?.agent?.provider || "claude";
  const count = sheet?.count;
  const waiting = row.status === "waiting";
  const canDecide = !waiting && store.canDecideProposal(ticket, sheet);
  const canClarify = store.canClarifyProposal(ticket, sheet, row);
  const plainReview = canDecide && !(canClarify && open.mode === "clarify");
  const counts = sheet?.counts;
  // A sheet of plain lines (T-1836) is decided whole: no counts to keep.
  const plain = store.proposalPlain(sheet);
  const blocked = plain && plainReview && (store.proposalBlocked(sheet, provider) || store.proposalDiffWaiting(shown));
  const sub = plain
    ? `${provider}${count ? ` · ${count} ${count === 1 ? "change" : "changes"}` : ""}`
    : canDecide && counts
    ? [
        provider,
        count ? `${count} ${count === 1 ? "change" : "changes"}` : "",
        `${counts.applied} kept`,
        counts.skipped > 0 ? `${counts.skipped} skipped` : "",
        counts.held > 0 ? `${counts.held} held` : "",
        counts.refused > 0 ? `${counts.refused} refused` : "",
      ].filter(Boolean).join(" · ")
    : `${provider}${count ? ` · ${count} ${count === 1 ? "change" : "changes"}` : ""} · nothing applied`;
  const busy = !!open?.pending;
  const close = () => store.closeProposal();
  return html`<dialog id="proposal-sheet" class="compose proposal-sheet" data-acts-on=${JSON.stringify(["proposal", ticket.id, row.id, row.revision])} ref=${ref} aria-labelledby="proposal-heading"
      onCancel=${(e) => {
        e.preventDefault();
        close();
      }}
      onClose=${close}
      onClick=${(e) => {
        if (e.target === e.currentTarget) close();
      }}>
    <div class="compose-form">
      <header class="proposal-head">
        <div class="proposal-title">
          <h2 id="proposal-heading" dir="auto">${sheet?.reason || row.reason}</h2>
          <p class="proposal-sub">${sub}</p>
        </div>
        <button data-press="close" type="button" class="icon-btn" aria-label="Close" disabled=${busy} onClick=${close}><${Icon} name="x" size=${20} /></button>
      </header>
      <div class="compose-body proposal-body" ref=${bodyRef}
          onScroll=${(e) => store.checkProposalDiffsVisible(e.currentTarget)}>
        ${blocked && html`<p class="proposal-blocked" role="status" dir="auto">${blocked}</p>`}
        ${sheet?.why && html`<p class="proposal-why" dir="auto">${sheet.why}</p>`}
        ${!read && html`<p class="proposal-note" role="status">Reading the changes…</p>`}
        ${read?.refused && html`<p class="proposal-note" role="status">${read.refused}</p>`}
        ${plain ? html`<${PlainProposal} store=${store} shown=${shown} sheet=${sheet} />` : (sheet?.groups || []).map((g, i) => canDecide
          ? html`<${DecidableProposalGroup} key=${store.proposalGroupKey(g, i)} store=${store} shown=${shown} group=${g} index=${i} busy=${busy} />`
          : html`<${ProposalGroup} key=${`${i}:${g.head}`} group=${g} truncated=${!!sheet.diff_truncated} />`)}
        ${!plain && !canDecide && sheet?.diff_truncated && !(sheet.groups || []).some((g) => g.diff?.length) &&
          html`<p class="proposal-note">The full diff is on the board.</p>`}
        ${!canDecide && !waiting && sheet && html`<p class="proposal-foot">${sheet.read_only_reason || (plain ? "Approve or reject it on the board." : "Apply or reject it on the board.")}</p>`}
      </div>
      ${plain && plainReview && html`<${PlainFooter} blocked=${blocked} canClarify=${canClarify} store=${store} shown=${shown} sheet=${sheet} provider=${provider} busy=${busy} />`}
      ${!(plain && plainReview) && (canDecide || canClarify) && sheet && html`<${ProposalFooter}
        store=${store} shown=${shown} sheet=${sheet} provider=${provider}
        canDecide=${canDecide} canClarify=${canClarify} busy=${busy} />`}
    </div>
  </dialog>`;
}

// The most diff rows a `CROWN.md` line shows before Show opens it, as on the
// board (`change_sheet::SHORT_DIFF`).
const SHORT_DIFF = 8;

// A list item's dash reads as a bullet, so it never reads as a removal.
const diffText = (t) => t.replace(/^[-*] /, "• ");

// One line per change in the Settings dialog's words, a new column's settings
// indented under it, a short CROWN.md diff under its line and a long one
// behind Show, then what the board will do without the person (T-1836). In
// the chat card (T-2138) `onShow` opens a long diff on the sheet instead.
export function PlainProposal({ store, shown, sheet, onShow }) {
  return html`<ul class="proposal-lines">${store.proposalLines(sheet).map((l, k) => {
      // A short diff is drawn inline, its cut rows read in as they come.
      const long = (l.diff || []).length > SHORT_DIFF || (l.diff_total || 0) > SHORT_DIFF;
      const open = !long || (!onShow && store.isProposalLineShown(shown, k));
      // An opened diff reads past what the answer cut, page by page.
      const ds = l.doc_rev ? store.proposalDiffState(shown, store.proposalLineGroup(l)) : null;
      const diff = (open && ds ? ds.rows : l.diff) || [];
      const whole = ds ? ds.allLoaded : true;
      const cls = ["proposal-line", l.indent && "proposal-line-sub", l.head && "proposal-line-head",
        !l.indent && !l.before && /^New /.test(l.what) && "proposal-line-new", l.changed && "proposal-line-changed", l.state && !l.changed && "proposal-line-so"].filter(Boolean).join(" ");
      const change = l.before ? `${l.before} → ${l.after}` : l.after;
      return html`<li key=${k} class=${cls} data-group-key=${"line:" + k}>
        <span class="proposal-line-what" dir="auto">${l.what}${l.indent && change ? ":" : ""}</span>
        ${change && html`<span class="proposal-line-change" dir="auto">${change}</span>`}
        ${l.state && html`<span class="proposal-line-state" dir="auto">${l.state}</span>`}
        ${long && html`<button data-press=${"line:" + k} type="button" class="btn btn-quiet proposal-line-show"
          aria-expanded=${onShow ? undefined : String(open)} aria-haspopup=${onShow ? "dialog" : undefined}
          onClick=${() => (onShow ? onShow(k) : store.toggleProposalLine(k))}>${open ? "Hide" : "Show"}</button>`}
        ${diff.length > 0 && open && html`<div class="attention-code proposal-diff proposal-line-diff">${diff.map((d, i) =>
          html`<div key=${i} class="proposal-diff-row" data-mark=${d.mark}>
            <span class="proposal-diff-mark">${d.mark === "@@" ? "" : d.mark}</span><span class="proposal-diff-text" dir="auto">${diffText(d.text)}</span>
          </div>`)}</div>`}
        ${diff.length > 0 && open && !whole &&
          html`<p class="proposal-note proposal-line-more">${ds?.loading ? "Reading the rest…" : "The whole diff is on the board."}</p>`}
      </li>`;
    })}</ul>
    ${store.proposalNotes(sheet).map((n, i) => html`<p key=${i} class="proposal-line-note" dir="auto">${n}</p>`)}`;
}

// A note past its limit holds the answer it goes with (T-1887). The store
// sends it as one line, trimmed, so the count, the mark and the buttons
// read it so.
export const noteOver = (note, maxNote) => overBytes(oneLine(note).trim(), maxNote);

// What the sheet leaves a note (T-1887 review): the sheet's greatest height
// (style.css: `dialog.compose`, and under a raised keyboard on a phone
// `dialog.proposal-sheet`), less its head, a few rows of the changes, and
// the rest of the footer's words, so the count and the answers stay on the
// sheet. Where even that leaves too little, the field keeps one line and the
// footer scrolls under its pinned answers.
function sheetRoom(el) {
  const dialog = el.closest("dialog");
  const foot = el.closest("footer");
  if (!dialog || !foot) return;
  const view = window.visualViewport;
  const raised = document.documentElement.dataset.keyboard === "up" && matchMedia("(max-width: 700px)").matches;
  const most = raised ? (view?.height || innerHeight) - 8 : Math.min(820, innerHeight - 48);
  const head = dialog.querySelector(".proposal-head")?.offsetHeight || 0;
  if (foot.classList.contains("proposal-plain")) return most - head - 96 - (foot.offsetHeight - el.offsetHeight);
  // While the note is written, the footer shows its foot (the field's
  // end, its count and the answers); its notice scrolls away above.
  if (el === document.activeElement && foot.scrollHeight > foot.clientHeight)
    requestAnimationFrame(() => { foot.scrollTop = foot.scrollHeight; });
  return most - head - 96 - (foot.scrollHeight - el.offsetHeight) - 2;
}

// One note of the sheet: its field and its count, the draft kept whole.
function ProposalNote({ store, maxNote, open, which, label, busy }) {
  const sent = oneLine(open.notes[which]).trim();
  return html`<label class="field proposal-note-field"><span>${label}</span>
      <${LineField} value=${open.notes[which]} disabled=${busy} aria-describedby=${`proposal-${which}-bytes`}
        invalid=${overBytes(sent, maxNote)} room=${sheetRoom}
        onInput=${(v) => store.setProposalNote(which, v)} /></label>
    <${ByteCount} id=${`proposal-${which}-bytes`} text=${sent} max=${maxNote} />`;
}

// One optional note, sent with whichever answer is chosen, then Approve and
// Reject. Approve is off, with one sentence, when the board moved since.
function PlainFooter({ store, shown, blocked, provider, busy, canClarify }) {
  const { open } = shown;
  const maxNote = noteLimit(store.proposalDecisionConnection(shown.ticket));
  const applyOver = noteOver(open.notes.apply, maxNote);
  return html`<footer class="compose-foot proposal-actions proposal-plain" onMouseDown=${(e) => {
      const field = document.activeElement;
      if (e.target.closest("button") && field?.matches("input,textarea") &&
          e.currentTarget.contains(field)) e.preventDefault();
    }}>
    ${open.error && html`<p class="compose-error proposal-error" role="alert">${open.error}</p>`}
    <${ProposalNote} maxNote=${maxNote} store=${store} open=${open} which="apply" busy=${busy}
      label=${`Note to ${provider} (optional), sent with your answer`} />
    <div class="proposal-action-row proposal-answers">
      <button data-press="approve" type="button" class="btn btn-pri" disabled=${busy || !!blocked || applyOver}
        onClick=${() => store.submitProposalApply()}>Approve</button>
      <button data-press="reject" type="button" class="btn" disabled=${busy || applyOver}
        onClick=${() => store.submitProposalReject()}>Reject</button>
      ${canClarify && html`<button data-press="clarify" type="button" class="btn btn-quiet" disabled=${busy}
        onClick=${() => store.setProposalMode("clarify")}>Clarify…</button>`}
    </div>
  </footer>`;
}

const Impact = ({ words }) => words?.length > 0 && html`<span class="proposal-impact">${words.join(" · ")}</span>`;

function ProposalGroup({ group, truncated }) {
  // Columns open; tiers and documents fold (P2).
  const folded = group.diff?.length > 0 || /^(New tier|Tier|Default tier|Board CROWN\.md|Global CROWN\.md)\b/.test(group.head);
  return html`<details class="proposal-group" open=${!folded}>
    <summary class="proposal-group-head"><span dir="auto">${group.head}</span><${Impact} words=${group.impact} /></summary>
    <dl class="proposal-rows">${(group.rows || []).map((r, i) => html`<div key=${i} class=${`proposal-row${r.skipped ? " proposal-skipped" : ""}`}>
      <dt class="proposal-label">${r.section && html`<span class="proposal-section">${r.section} · </span>`}<span dir="auto">${r.label}</span></dt>
      <dd class="proposal-change"><span dir="auto">${r.before ? `${r.before} → ${r.after}` : r.after}</span><${Impact} words=${r.impact} /></dd>
      ${r.why && html`<dd class="proposal-reason" dir="auto">“${r.why}”</dd>`}
      ${(r.skipped || r.status) && html`<dd class="proposal-state">${[r.skipped && "skipped on the board", r.status].filter(Boolean).join(" · ")}</dd>`}
    </div>`)}</dl>
    ${group.diff?.length > 0 && html`<${CodeBox} cls="attention-code proposal-diff" what="diff" measureKey=${group.diff.length}>
      ${group.diff.map((d, i) => html`<div key=${i} class="proposal-diff-row" data-mark=${d.mark}>
        <span class="proposal-diff-mark">${d.mark}</span><span class="proposal-diff-line">${d.line ?? ""}</span><span class="proposal-diff-text" dir="auto">${d.text}</span>
      </div>`)}</${CodeBox}>`}
    ${group.diff?.length > 0 && truncated && html`<p class="proposal-note">The full diff is on the board.</p>`}
  </details>`;
}

function DecidableProposalGroup({ store, shown, group, index, busy }) {
  const { open, ticket, row } = shown;
  const groupKey = store.proposalGroupKey(group, index);
  const isOpen = store.isProposalGroupOpen(group, index);
  const diffRead = store.isProposalGroupDiffRead(shown, group);
  const states = [...(group.states || []).filter((s) => s !== "unread")];
  if (group.unread_diff && !diffRead) states.push("unread");
  const showGroupImpact = group.tick !== "skipped" && group.impact?.length > 0;
  const canToggle = !open.armed && open.mode === "review";
  const groupIdx = group.index ?? index;
  const headId = `proposal-g-${groupIdx}`;
  const multi = (group.rows || []).length > 1;
  const isNewCol = /^New column\b/.test(group.head || "");
  const diffState = group.doc ? store.proposalDiffState(shown, group) : null;
  const diffRows = diffState ? diffState.rows : (group.diff || []);
  const diffSig = group.doc ? store.proposalDiffSig(shown, group) : "";
  return html`<section class=${`proposal-group${group.tick === "skipped" ? " proposal-group-skipped" : ""}`}
      data-acts-on=${JSON.stringify(["group", groupIdx])} data-group-key=${groupKey} data-open=${String(isOpen)}>
    <div class="proposal-group-bar">
      <button type="button" class="proposal-group-fold" id=${headId} aria-expanded=${String(isOpen)}
          onClick=${() => store.toggleProposalGroup(group, index)}>
        <span class="proposal-fold-mark" aria-hidden="true">${isOpen ? "▾" : "▸"}</span>
        <span class="proposal-group-name" dir="auto">${group.head}</span>
        ${(showGroupImpact || states.length > 0) && html`<span class="proposal-group-meta">
          ${showGroupImpact && html`<${Impact} words=${group.impact} />`}
          ${showGroupImpact && states.length > 0 && html`<span class="proposal-group-state"> · </span>`}
          ${states.length > 0 && html`<span class="proposal-group-state">${states.join(" · ")}</span>`}
        </span>`}
      </button>
      ${canToggle && group.toggle && html`<button type="button" data-press=${group.toggle} class="btn btn-quiet proposal-toggle"
        aria-describedby=${headId} disabled=${busy}
        onClick=${() => store.toggleProposalSkip(ticket, row.id, { kind: "group", group: groupIdx }, group.toggle === "skip")}>
        ${group.toggle === "skip" ? "Skip" : "Keep"}</button>`}
    </div>
    ${isOpen && html`<dl class="proposal-rows">${(group.rows || []).map((r, i) => {
      const rowToggle = canToggle && multi && r.toggle && !(i === 0 && isNewCol && !r.section);
      const rowId = `proposal-r-${groupIdx}-${i}`;
      return html`<div key=${r.key || i} class=${`proposal-row${r.skipped ? " proposal-skipped" : ""}`}>
        <div class="proposal-row-bar">
          <div class="proposal-row-main">
            <dt class="proposal-label" id=${rowId}>${r.section && html`<span class="proposal-section">${r.section} · </span>`}<span dir="auto">${r.label}</span></dt>
            <dd class="proposal-change"><span dir="auto">${r.before ? `${r.before} → ${r.after}` : r.after}</span>${multi && !r.skipped && html`<${Impact} words=${r.impact} />`}</dd>
          </div>
          ${rowToggle && html`<button type="button" data-press=${JSON.stringify([r.key,r.toggle])} class="btn btn-quiet proposal-toggle"
            aria-describedby=${rowId} disabled=${busy}
            onClick=${() => store.toggleProposalSkip(ticket, row.id, { kind: "row", key: r.key }, r.toggle === "skip")}>
            ${r.toggle === "skip" ? "Skip" : "Keep"}</button>`}
        </div>
        ${r.why && html`<dd class="proposal-reason" dir="auto">“${r.why}”</dd>`}
        ${(r.skipped || r.status) && html`<dd class="proposal-state">${[r.skipped && "skipped", r.status].filter(Boolean).join(" · ")}</dd>`}
      </div>`;
    })}</dl>`}
    ${isOpen && diffRows.length > 0 && html`<${CodeBox}
        cls="attention-code proposal-diff" what="diff"
        measureKey=${`${diffSig}:${diffRows.length}`}
        forceWhole=${store.isProposalGroupWhole(group, index)}
        onCutChange=${(cut) => store.setProposalGroupCut(group, index, cut)}>
      ${diffRows.map((d, i) => html`<div key=${i} class="proposal-diff-row" data-mark=${d.mark}
          data-diff-last=${diffSig && diffState?.allLoaded && i === diffRows.length - 1 ? diffSig : undefined}>
        <span class="proposal-diff-mark">${d.mark}</span><span class="proposal-diff-line">${d.line ?? ""}</span><span class="proposal-diff-text" dir="auto">${d.text}</span>
      </div>`)}</${CodeBox}>`}
    ${isOpen && diffState?.loading && html`<p class="proposal-note" role="status">Reading full diff…</p>`}
  </section>`;
}

function ProposalFooter({ store, shown, sheet, provider, canDecide, canClarify, busy }) {
  const { open } = shown;
  const clarifyRef = useRef();
  useLayoutEffect(() => {
    if (open.mode === "clarify") clarifyRef.current?.focus({ preventScroll: true });
  }, [open.mode]);
  const counts = sheet.counts || { applied: 0, skipped: 0, held: 0, refused: 0 };
  const applied = counts.applied ?? 0;
  const refused = counts.refused ?? 0;
  const unread = canDecide ? store.firstUnreadProposalGroup(shown) : null;
  const applyWords = `${applied} ${applied === 1 ? "change" : "changes"}`;
  const maxNote = noteLimit(store.proposalDecisionConnection(shown.ticket));
  const applyOver = noteOver(open.notes.apply, maxNote);
  const rejectOver = noteOver(open.notes.reject, maxNote);
  const clarifySent = open.clarifyText.trim() ? answerLines(open.clarifyText) : "";
  const clarifyOver = overBytes(clarifySent, ANSWER_MAX_BYTES);
  return html`<footer class="compose-foot proposal-actions" onMouseDown=${(e) => {
      const field = document.activeElement;
      if (e.target.closest("button") && field?.matches("input,textarea") &&
          e.currentTarget.contains(field)) e.preventDefault();
    }}>
    ${open.error && html`<p class="compose-error proposal-error" role="alert">${open.error}</p>`}
    ${open.mode === "clarify" ? html`<div class="proposal-clarify">
      <label class="field"><span>Ask ${provider}</span>
        <textarea ref=${clarifyRef} rows="2" dir="auto" value=${open.clarifyText} disabled=${busy}
          aria-invalid=${String(clarifyOver)} aria-describedby="proposal-clarify-bytes"
          onInput=${(e) => store.setProposalClarify(e.currentTarget.value)}></textarea>
      </label>
      <${ByteCount} id="proposal-clarify-bytes" text=${clarifySent} max=${ANSWER_MAX_BYTES} />
      <div class="proposal-action-row">
        <button data-press="send-question" type="button" class="btn btn-pri" disabled=${busy || !open.clarifyText.trim() || clarifyOver}
          onClick=${() => store.sendProposalClarify()}>Send question</button>
        <button data-press="clarify-back" type="button" class="btn btn-quiet" disabled=${busy}
          onClick=${() => store.setProposalMode("review")}>Back</button>
      </div>
    </div>` : !canDecide ? html`<div class="proposal-action-row">
      <button data-press="clarify" type="button" class="btn btn-quiet" disabled=${busy}
        onClick=${() => store.setProposalMode("clarify")}>Clarify…</button>
    </div>` : open.armed ? html`<div class="proposal-armed">
      <p class="proposal-arm-head">Confirm impact of ${applied} kept ${applied === 1 ? "change" : "changes"}:</p>
      <ul class="proposal-impacts">${(sheet.impacts || []).map((imp, i) => html`<li key=${i} class="proposal-impact-line">
        <span class="proposal-impact">${imp.word}</span><span dir="auto">${imp.detail}</span>
      </li>`)}</ul>
      ${open.noteOpen === "apply" || applyOver
        ? html`<${ProposalNote} maxNote=${maxNote} store=${store} open=${open} which="apply" label="Note for Apply" busy=${busy} />`
        : open.notes.apply.trim() && html`<div class="proposal-arm-note">
            <span>Note for Apply: <strong dir="auto">${open.notes.apply.trim()}</strong></span>
            <button data-press="edit-note" type="button" class="btn btn-quiet" disabled=${busy}
              onClick=${() => store.toggleProposalNote("apply")}>Edit</button>
          </div>`}
      <div class="proposal-action-row">
        <button data-press="apply-confirm" type="button" class="btn btn-pri" disabled=${busy || applied === 0 || refused > 0 || applyOver}
          onClick=${() => store.submitProposalApply()}>Confirm apply (${applyWords})</button>
        <button data-press="disarm" type="button" class="btn btn-quiet" disabled=${busy}
          onClick=${() => store.disarmProposal()}>Back</button>
      </div>
    </div>` : html`
      ${unread
        ? html`<p class="proposal-gate-note" role="status">Read the kept CROWN.md diff to its end before applying.</p>
          <div class="proposal-action-row">
            <button data-press="diff" type="button" class="btn btn-pri" disabled=${busy}
              onClick=${() => store.readNextProposalDiff()}>Read diff</button>
          </div>`
        : html`<div class="proposal-action-row">
            <button data-press="apply-arm" type="button" class="btn btn-pri" disabled=${busy || applied === 0 || refused > 0 || applyOver}
              onClick=${() => store.pressProposalApply()}>Apply ${applyWords}</button>
            <button data-press="apply-note" type="button" class="btn btn-quiet" aria-expanded=${String(open.noteOpen === "apply" || applyOver)} disabled=${busy || applyOver}
              onClick=${() => store.toggleProposalNote("apply")}>+ Note</button>
          </div>
          ${(open.noteOpen === "apply" || applyOver) && html`<${ProposalNote} maxNote=${maxNote} store=${store} open=${open} which="apply" label="Note for Apply" busy=${busy} />`}`}
      <div class="proposal-action-row">
        <button data-press="reject-proposal" type="button" class="btn" disabled=${busy || rejectOver}
          onClick=${() => store.submitProposalReject()}>Reject proposal</button>
        <button data-press="reject-note" type="button" class="btn btn-quiet" aria-expanded=${String(open.noteOpen === "reject" || rejectOver)} disabled=${busy || rejectOver}
          onClick=${() => store.toggleProposalNote("reject")}>+ Note</button>
      </div>
      ${(open.noteOpen === "reject" || rejectOver) && html`<${ProposalNote} maxNote=${maxNote} store=${store} open=${open} which="reject" label="Note for Reject" busy=${busy} />`}
      ${canClarify && html`<div class="proposal-action-row">
        <button data-press="clarify" type="button" class="btn btn-quiet" disabled=${busy}
          onClick=${() => store.setProposalMode("clarify")}>Clarify…</button>
      </div>`}
    `}
  </footer>`;
}
