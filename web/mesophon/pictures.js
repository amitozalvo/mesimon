// Pictures in a note (T-629): a photo or screenshot picked on the phone
// becomes the PNG or JPEG the desk keeps, named `[Image #N]` in the draft as the
// desk's editor names it, and linked to the host's id only once it is sent.
// The page draws its own thumbnails on a canvas: the relay's CSP admits no
// `blob:` or `data:` image, and a decoded bitmap needs neither.

// The host's limits (`mesimon_core::attachment`) and one `upload` piece
// (`mesophon::PICTURE_CHUNK_BYTES`), cut so a sealed piece fits a frame.
export const PICTURE_MAX_BYTES = 10 * 1024 * 1024;
export const PICTURE_MAX_PIXELS = 25_000_000;
export const PICTURE_CHUNK_BYTES = 80 * 1024;
// A phone photo is 12 megapixels; as a PNG at that size it outgrows the
// host's 10 MiB. The long edge is cut to this first, which keeps a phone
// screenshot sharp enough to read.
const LONG_EDGE = 2048;
// Most pictures one message, note or ticket holds, and an eighth of what the
// host lets a phone stage at once, so eight always fit (T-2145).
export const PICTURES_MAX = 8;
export const PICTURE_SHARE_BYTES = 5 * 1024 * 1024;
// Up to this a picture stays the lossless PNG. Past it an opaque one is a
// camera's: noise a PNG spends 6 to 9 MiB on, and a JPEG at this quality 1
// to 2 (WebKit's the larger) with nothing to see for it (T-2145).
const PNG_KEEP_BYTES = 1.5 * 1024 * 1024;
const JPEG_QUALITY = 0.88;
const THUMB = 160;

const TOKEN = /\[Image #(\d+)\](?!\()/g;

// The numbers a draft names and has not linked yet, in order of first use.
export function unlinked(text) {
  const seen = [];
  for (const [, n] of text.matchAll(TOKEN)) if (!seen.includes(Number(n))) seen.push(Number(n));
  return seen;
}

// The number the next picture takes: past every one the text names,
// linked or not, and every one the draft still holds.
export function nextNumber(text, held = []) {
  let top = 0;
  for (const [, n] of text.matchAll(/\[Image #(\d+)\]/g)) top = Math.max(top, Number(n));
  for (const n of held) top = Math.max(top, n);
  return top + 1;
}

// The draft's words with each sent picture linked to its host id.
export function linked(text, ids) {
  return text.replace(TOKEN, (whole, n) => (ids.has(Number(n)) ? `${whole}(mesimon-attachment:${ids.get(Number(n))})` : whole));
}

// `text` at the length it will be saved at, before `pictures` have their
// ids (T-2145): the host's are ULIDs, 26 characters each.
export const asLinked = (text, pictures) => linked(text, new Map(pictures.map((p) => [p.n, "0".repeat(26)])));

// `linked` taken back for the uploads in `ids`: a save that did not land
// is a draft again, and its pictures are the draft's to send (T-1892).
export function relinkable(text, ids) {
  return text.replace(/(\[Image #\d+\])\(mesimon-attachment:([^)]*)\)/g, (whole, token, id) => (ids.has(id) ? token : whole));
}

// The draft's words without one picture's names.
export function withoutPicture(text, n) {
  return text.replace(new RegExp(`[ \\t]?\\[Image #${n}\\](?!\\()`, "g"), "");
}

// `[Image #N]` placed at `at`, with a space either side where words touch.
export function insertToken(text, at, n, label = `Image #${n}`) {
  const where = Math.max(0, Math.min(at ?? text.length, text.length));
  const before = text.slice(0, where);
  const after = text.slice(where);
  const token = `${before && !/\s$/.test(before) ? " " : ""}[${label}]${after && !/^\s/.test(after) ? " " : ""}`;
  return { text: before + token + after, at: where + token.length };
}

function canvas(width, height) {
  if (typeof OffscreenCanvas === "function") return new OffscreenCanvas(width, height);
  const c = document.createElement("canvas");
  c.width = width;
  c.height = height;
  return c;
}

function drawn(source, width, height) {
  const c = canvas(width, height);
  const ink = c.getContext("2d");
  ink.imageSmoothingQuality = "high";
  ink.drawImage(source, 0, 0, width, height);
  return c;
}

// `c` as `type`, or nothing where this browser has no such encoder: it
// answers with a PNG then.
async function encoded(c, type, quality) {
  const blob = c.convertToBlob
    ? await c.convertToBlob({ type, quality })
    : await new Promise((resolve) => c.toBlob(resolve, type, quality));
  if (!blob || (type !== "image/png" && blob.type !== type)) return undefined;
  return new Uint8Array(await blob.arrayBuffer());
}

function opaque(c) {
  const { data } = c.getContext("2d").getImageData(0, 0, c.width, c.height);
  for (let i = 3; i < data.length; i += 4) if (data[i] !== 255) return false;
  return true;
}

async function decoded(file) {
  try {
    return await createImageBitmap(file, { imageOrientation: "from-image" });
  } catch {
    throw new Error("This browser cannot read that picture.");
  }
}

// `source` drawn within the page's bounds and handed to `make`, smaller each
// time until that answers.
async function fitted(source, make) {
  const { width: w, height: h } = source;
  let scale = Math.min(1, LONG_EDGE / Math.max(w, h), Math.sqrt(PICTURE_MAX_PIXELS / (w * h)));
  for (;;) {
    const width = Math.max(1, Math.round(w * scale));
    const height = Math.max(1, Math.round(h * scale));
    const made = await make(drawn(source, width, height));
    if (made) return { ...made, width, height };
    scale *= 0.75;
  }
}
const pngIn = async (c, max) => {
  const bytes = await encoded(c, "image/png");
  if (!bytes) throw new Error("could not make a PNG");
  return bytes.length <= max ? { bytes, type: "image/png" } : undefined;
};

function small(source, width, height) {
  const t = Math.min(1, THUMB / Math.max(width, height));
  return createImageBitmap(source, {
    resizeWidth: Math.max(1, Math.round(width * t)),
    resizeHeight: Math.max(1, Math.round(height * t)),
    resizeQuality: "medium",
  });
}
const blobOf = ({ bytes, type = "image/png" }) => new Blob([bytes], { type });
// The small bitmap of a picture already made, from its own bytes.
export const thumbOf = (made) => small(blobOf(made), made.width, made.height);

// A picked file as the picture the host keeps, its size, and a small bitmap
// to show. Anything the browser can decode goes in; what comes out is within
// the host's limits, upright, and without the photo's metadata: a camera's
// photo as a JPEG, and a PNG for all else. A file that is a PNG already is a
// screenshot, whose small text a JPEG would smear, so it stays one for as
// long as eight fit.
export async function picture(file) {
  const bitmap = await decoded(file);
  try {
    const keep = file.type === "image/png" ? PICTURE_SHARE_BYTES : PNG_KEEP_BYTES;
    const made = await fitted(bitmap, async (c) => {
      const png = await pngIn(c, PICTURE_SHARE_BYTES);
      if (png && png.bytes.length <= keep) return png;
      const jpeg = opaque(c) ? await encoded(c, "image/jpeg", JPEG_QUALITY) : undefined;
      return jpeg && jpeg.length <= PICTURE_SHARE_BYTES ? { bytes: jpeg, type: "image/jpeg" } : png;
    });
    return { ...made, thumb: await small(bitmap, made.width, made.height) };
  } finally {
    bitmap.close?.();
  }
}

// A JPEG's bytes for a host from before `picture_jpeg_v1`, which takes a PNG
// alone. Asked as it goes up, since the computer a picture is for may be out
// of reach, or another one, when it is picked.
export async function pngBytes(made) {
  const bitmap = await decoded(blobOf(made));
  try {
    return (await fitted(bitmap, (c) => pngIn(c, PICTURE_MAX_BYTES))).bytes;
  } finally {
    bitmap.close?.();
  }
}

// One piece of `bytes` as the `upload` op's base64.
export function pieceOf(bytes, offset) {
  const slice = bytes.subarray(offset, offset + PICTURE_CHUNK_BYTES);
  let binary = "";
  for (let i = 0; i < slice.length; i += 0x8000) binary += String.fromCharCode(...slice.subarray(i, i + 0x8000));
  return { data: btoa(binary), end: offset + slice.length };
}

// Match only draft markers. A Markdown target the person already supplied stays theirs.
export function promptMarkers(text, attachments, replace) {
  const labels = new Map(attachments.map((p) => [p.label || `Image #${p.n}`, p]));
  return text.replace(/\[([^\[\]\n]+)\](?!\()/g, (marker, label) => {
    const item = labels.get(label);
    return item ? replace(marker, item) : marker;
  });
}

// `share` is how many MiB the host lets one phone stage at once.
export async function promptFile(file, draft, share) {
  if (!file.name || /[\x00-\x1f\x7f/\\]/u.test(file.name) || new TextEncoder().encode(file.name).length > 255)
    throw new Error("Choose a file with a valid name.");
  if (file.size > PICTURE_MAX_BYTES) throw new Error("File exceeds 10 MiB.");
  if (draft.pictures.length >= PICTURES_MAX || draft.pictures.reduce((n, p) => n + p.bytes.length, file.size) > share * 1024 * 1024)
    throw new Error(`The draft can hold eight attachments and ${share} MiB.`);
  return { name: file.name, bytes: new Uint8Array(await file.arrayBuffer()) };
}

export function fileLabel(name, text, held) {
  const base = name.replaceAll("[", "(").replaceAll("]", ")");
  let label = base;
  for (let n = 2; /^Image #\d+$/.test(label) || text.includes(`[${label}]`) || held.some(p => p.label === label); n++)
    label = `${base} #${n}`;
  return label;
}
