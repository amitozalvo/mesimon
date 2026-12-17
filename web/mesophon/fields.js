// Fields with a byte limit the daemon enforces (T-1887): the person sees
// the count as the words near it and how far over they are, the field says
// it is invalid, and the words stay theirs until they fit.
import { html, useLayoutEffect, useRef } from "./html.js";

// A hand's or a proposal's note: one readable line (decisions.rs `note_refusal`,
// proposals.rs `note_ok`, answers.rs `valid_words(n, 512)`).
export const LINE_NOTE_MAX_BYTES = 512;
// A written answer or a question back (answers.rs `ANSWER_MAX`).
export const ANSWER_MAX_BYTES = 8192;

const encoder = new TextEncoder();
export const byteCount = (text) => encoder.encode(text || "").length;
export const overBytes = (text, max) => byteCount(text) > max;

// The count shows from four fifths of the limit on.
export function ByteCount({ text, max, id }) {
  const n = byteCount(text);
  if (n < max * 0.8) return null;
  const over = n > max;
  const shown = (v) => v.toLocaleString("en-US");
  return html`<span id=${id} class="field-bytes" data-over=${String(over)}>${shown(n)} of ${shown(max)} bytes${over ? ` · ${shown(n - max)} over` : ""}</span>`;
}

// One line that wraps and grows as it is written, so the whole note is in
// view. A line break never goes in: Enter is inert and a pasted break is a
// space, as the board's own note field does with a paste. It grows by
// `field-sizing: content`, an engine without it measured by hand, as the
// ask field does. Once its words wrap it is `data-wrapped` until emptied,
// so a layout may give it the whole width without flipping back and forth.
export function LineField({ value, onInput, max = LINE_NOTE_MAX_BYTES, ...rest }) {
  const ref = useRef();
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    if (!CSS.supports("field-sizing", "content")) {
      el.style.height = "";
      el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
    }
    const style = getComputedStyle(el);
    const line = parseFloat(style.lineHeight) || 24;
    const words = el.scrollHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom);
    if (!value) delete el.dataset.wrapped;
    else if (words > line * 1.5) el.dataset.wrapped = "true";
  }, [value]);
  return html`<textarea ref=${ref} rows="1" dir="auto" autocomplete="off" enterkeyhint="done" class="line-field"
    ...${rest} value=${value} aria-invalid=${String(overBytes(value, max))}
    onKeyDown=${(e) => { if (e.key === "Enter" && !e.isComposing) e.preventDefault(); }}
    onInput=${(e) => {
      const el = e.currentTarget;
      if (/[\r\n\u2028\u2029]/.test(el.value)) {
        const at = el.selectionStart;
        el.value = el.value.replace(/\r\n|[\r\n\u2028\u2029]/g, " ");
        el.setSelectionRange(Math.min(at, el.value.length), Math.min(at, el.value.length));
      }
      onInput(el.value);
    }}></textarea>`;
}
