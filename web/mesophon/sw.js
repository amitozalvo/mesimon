// The page's service worker (T-497). It keeps a whole copy of the page's own
// files and opens the page from it at once (T-2087), signal or none: the
// remembered board draws while the page connects. Behind that opening it asks
// the relay's build and, when it is another, keeps a new whole copy for the
// next one. The first opening ever, and one the person asked the relay for
// ("Load the new version"), are the network's. A WebSocket never passes
// through a service worker, so the host channel and the mailbox are untouched.

const PREFIX = "mesophon-page-";
// Every file the page is made of, the page itself first. `assets.test.js`
// checks this is exactly what index.html reaches.
const PAGE = [
  "./",
  "./style.css",
  "./app.js",
  "./awareness.js",
  "./board.js",
  "./cluster.js",
  "./compose.js",
  "./connection.js",
  "./detail.js",
  "./dialogs.js",
  "./edits.js",
  "./fields.js",
  "./html.js",
  "./icons.js",
  "./identity.js",
  "./letters.js",
  "./lists.js",
  "./mailbox.js",
  "./markdown.js",
  "./notes.js",
  "./notepad.js",
  "./pictures.js",
  "./pill.js",
  "./queue.js",
  "./summary.js",
  "./sent.js",
  "./sessions.js",
  "./shelf.js",
  "./shell.js",
  "./shin.js",
  "./starts.js",
  "./store.js",
  "./transcript.js",
  "./swipe.js",
  "./themes.js",
  "./viewport.js",
  "./vendor/preact.module.js",
  "./vendor/hooks.module.js",
  "./vendor/htm.module.js",
  "./fonts/plex-sans-latin.woff2",
  "./fonts/plex-sans-latin-ext.woff2",
  "./fonts/plex-sans-hebrew-400.woff2",
  "./fonts/plex-sans-hebrew-500.woff2",
  "./fonts/plex-sans-hebrew-600.woff2",
  "./fonts/plex-mono-400-latin.woff2",
  "./fonts/plex-mono-400-latin-ext.woff2",
  "./fonts/plex-mono-500-latin.woff2",
  "./fonts/plex-mono-500-latin-ext.woff2",
  "./pkg/mesimon_web.js",
  "./pkg/mesimon_web_bg.wasm",
  "./manifest.webmanifest",
  "./icons/icon-192.png",
  "./icons/icon-512.png",
  "./icons/maskable-512.png",
  "./icons/apple-touch-icon.png",
];
// Where a copy notes which build it holds, written last: a copy without it is
// not whole, or was made by a worker from before T-2087, whose list of files
// may not have been that build's.
const VERSION = "./.build";
// Which copy each page came from, for a worker started after it opened.
const PINS = "mesophon-pins";
// Made by the page as it reloads for the relay's own page (store.js, `reload`).
const RELAY = "mesophon-ask-relay";
// How long such a load waits for the network before the kept copy opens.
const WAIT_MS = 6000;
// With no build, Last-Modified or ETag to compare, how often it is renewed.
const STALE_MS = 60 * 60 * 1000;
// How long a new copy stands before the older ones go: a page may have chosen
// one of them just before, and still be loading.
const SETTLE_MS = 60 * 1000;

// The copy each open page takes every file from, by client, or `network`: a
// page is never half one build and half another.
const served = new Map();

self.addEventListener("install", (event) => {
  event.waitUntil(keep().then(() => self.skipWaiting()));
});
self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  // The page asking the relay itself: the network, always.
  if (request.cache === "no-store") return;
  if (request.mode !== "navigate") return event.respondWith(file(event));
  // Another page the relay may serve is not this one.
  const page = new URL("./", self.location).pathname;
  if ([page, `${page}index.html`].includes(url.pathname)) event.respondWith(open(event));
});

const madeAt = (name) => Number(name.slice(PREFIX.length));
// Every copy's name, the newest first. Names carry the time they were made.
async function copies() {
  return (await caches.keys()).filter((name) => name.startsWith(PREFIX)).sort().reverse();
}
// A file of one copy. Never `caches.open`, which would make a copy anew.
const inCopy = (name, request) => caches.match(request, { cacheName: name, ignoreSearch: true });
// The newest whole copy's name.
async function current() {
  for (const name of await copies()) if (await inCopy(name, VERSION)) return name;
}

// The relay's answer for a file, asked past the HTTP cache (T-1864). The
// relay says only Last-Modified, which lets a browser keep a file for a
// tenth of its age without asking: a module fetched a week before a release
// would run for most of a day after it, beside a page of the new build. A
// revalidation answers 304 when nothing changed.
const network = (request) => fetch(request, { cache: "no-cache" });

const versionOf = (response) => response.headers.get("last-modified") || response.headers.get("etag") || "";

// What the relay serves now: its own word for the build (`/version`, T-1866)
// and the page's date.
async function stamp() {
  const [page, version] = await Promise.all([network("./"), fetch("./version", { cache: "no-store" })]);
  if (!page.ok) throw new Error(`the page answered ${page.status}`);
  return JSON.stringify({ modified: versionOf(page), build: version.ok ? await version.text() : "" });
}
const NOTHING = JSON.stringify({ modified: "", build: "" });

// The files of the build being copied, by its own worker's list: this worker
// may be an older build's, and a page short of a module cannot load.
async function pageFiles() {
  const worker = await (await network("./sw.js")).text();
  const list = /const PAGE = \[([^\]]*)\]/.exec(worker);
  return list ? [...list[1].matchAll(/"([^"]+)"/g)].map((file) => file[1]) : PAGE;
}

// A new copy of every file, fetched past the HTTP cache and under a new name.
// The relay is asked its build before and after, so files fetched across a
// release never make a copy.
async function keep() {
  const build = await stamp();
  const files = await pageFiles();
  const responses = await Promise.all(
    files.map(async (url) => {
      const response = await network(url);
      if (!response.ok) throw new Error(`${url} answered ${response.status}`);
      return response;
    }),
  );
  if ((await stamp()) !== build) throw new Error("another build came while this one was copied");
  const name = `${PREFIX}${Date.now()}`;
  const cache = await caches.open(name);
  try {
    await Promise.all(files.map((url, i) => cache.put(url, responses[i])));
    await cache.put(VERSION, new Response(build));
  } catch (error) {
    await caches.delete(name);
    throw error;
  }
}

// The older copies go once the newest has stood a minute, but for one an
// open page came from.
async function sweep() {
  const newest = await current();
  if (!newest || Date.now() - madeAt(newest) < SETTLE_MS) return;
  const used = new Set([newest]);
  const pins = await caches.open(PINS);
  for (const pin of await pins.keys()) {
    const { name, at } = await (await pins.match(pin)).json();
    // A page still loading may not be listed yet.
    if (Date.now() - at < SETTLE_MS || (await self.clients.get(new URL(pin.url).searchParams.get("client")))) used.add(name);
    else await pins.delete(pin);
  }
  for (const name of await copies())
    // One newer than the newest whole one is being made, or was cut short.
    if (!used.has(name) && Date.now() - madeAt(name) >= SETTLE_MS) await caches.delete(name);
}

// Behind an opening: keep a new copy when the relay serves another build,
// or, when it cannot say, once an hour.
async function renew() {
  await sweep();
  const name = await current();
  if (name) {
    const kept = await (await inCopy(name, VERSION)).text();
    const build = await stamp();
    if (build === NOTHING ? Date.now() - madeAt(name) < STALE_MS : build === kept) return;
  }
  await keep();
}

const pinOf = (client) => `./.pin?client=${encodeURIComponent(client)}`;

// The page from a copy, or nothing. `how` is `saved` where that is how it
// opens, `kept` where the network was asked and did not answer; the page is
// told that, and the build it is.
async function fromCopy(client, how) {
  const name = await current();
  if (!name) return;
  // Pinned before anything of it is read.
  served.set(client, name);
  await (await caches.open(PINS)).put(pinOf(client), new Response(JSON.stringify({ name, at: Date.now() })));
  const [page, version] = await Promise.all([inCopy(name, "./"), inCopy(name, VERSION)]);
  if (!page || !version) return;
  const { build } = JSON.parse(await version.text());
  const headers = new Headers(page.headers);
  headers.delete("content-length");
  const html = (await page.text()).replace("<html", `<html data-page="${how}" data-build="${encodeURIComponent(build)}"`);
  return new Response(html, { status: 200, statusText: "OK", headers });
}

// A page load. A browser that does not name the page being opened could not
// be held to one copy, so its page is the network's.
async function open(event) {
  const client = event.resultingClientId;
  for (const id of served.keys()) if (!(await self.clients.get(id))) served.delete(id);
  // The page's own ask for the relay's build, once.
  const asked = await caches.delete(RELAY);
  if (client && !asked) {
    const saved = await fromCopy(client, "saved").catch(() => undefined);
    if (saved) {
      event.waitUntil(renew().catch(() => {}));
      return saved;
    }
  }
  const relay = network(event.request);
  // A load the kept copy answered may still fail later; nobody waits on it.
  relay.catch(() => {});
  let response;
  try {
    response = await Promise.race([relay, new Promise((resolve) => setTimeout(resolve, WAIT_MS))]);
  } catch {
    response = undefined;
  }
  if (!response) return (client && (await fromCopy(client, "kept").catch(() => undefined))) || relay;
  if (client) served.set(client, "network");
  event.waitUntil(renew().catch(() => {}));
  return response;
}

// Any other file: from the page's own copy when the page came from one, else
// from the network, falling back to the newest copy.
async function file(event) {
  const { request, clientId } = event;
  let name = served.get(clientId);
  if (!name && clientId) {
    const pin = await caches.match(pinOf(clientId), { cacheName: PINS });
    served.set(clientId, (name = pin ? (await pin.json()).name : "network"));
  }
  if (name && name !== "network") {
    const saved = await inCopy(name, request);
    if (saved) return saved;
  }
  try {
    return await network(request);
  } catch (error) {
    const newest = await current();
    const kept = newest && (await inCopy(newest, request));
    if (kept) return kept;
    throw error;
  }
}
