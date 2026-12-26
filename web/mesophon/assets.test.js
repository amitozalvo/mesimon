import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFileSync } from "node:child_process";

const source = path.dirname(fileURLToPath(import.meta.url));
const stage = path.resolve(source, "../../ci/stage-mesophon.sh");
const listed = path.resolve(source, "../../ci/remote-page/files.txt");
test("the deployable browser package contains every referenced file and no test harness", async () => {
  const scratch = await fs.mkdtemp(path.join(os.tmpdir(), "mesophon-assets-"));
  try {
    const fixture = path.join(scratch, "source");
    const output = path.join(scratch, "runtime");
    await fs.mkdir(fixture);
    for (const name of await fs.readdir(source)) {
      if (/\.(html|css|js|webmanifest)$/.test(name))
        await fs.copyFile(path.join(source, name), path.join(fixture, name));
    }
    for (const dir of ["vendor", "fonts", "icons"])
      await fs.cp(path.join(source, dir), path.join(fixture, dir), { recursive: true });
    // Packaging does not depend on crypto execution. The browser and relay
    // suites separately exercise the real Wasm build and encrypted transport.
    await fs.mkdir(path.join(fixture, "pkg"));
    await fs.writeFile(
      path.join(fixture, "pkg/mesimon_web.js"),
      "// generated facade\n",
    );
    await fs.writeFile(
      path.join(fixture, "pkg/mesimon_web_bg.wasm"),
      "wasm fixture",
    );
    for (const name of ["mesimon_web.d.ts", "mesimon_web_bg.wasm.d.ts"])
      await fs.writeFile(path.join(fixture, "pkg", name), "export {};\n");
    await fs.mkdir(path.join(fixture, "node_modules"));
    await fs.writeFile(path.join(fixture, "package.json"), "{}");
    execFileSync("sh", [stage, output, fixture]);
    // The published page is exactly these files (T-2102): its build stops on
    // any other set, so a new or removed file changes the list with it.
    const staged = (await fs.readdir(output, { recursive: true, withFileTypes: true }))
      .filter((entry) => !entry.isDirectory())
      .map((entry) => path.relative(output, path.join(entry.parentPath ?? entry.path, entry.name)))
      .sort();
    assert.deepEqual(staged, (await fs.readFile(listed, "utf8")).trimEnd().split("\n"), "ci/remote-page/files.txt");
    const visited = new Set();
    // Follow HTML src/href, JavaScript imports and the service worker's
    // registration, CSS url() references and the manifest's icons.
    async function follow(name) {
      if (visited.has(name)) return;
      visited.add(name);
      const content = await fs.readFile(path.join(output, name), "utf8");
      const references = name.endsWith(".html")
        ? [...content.matchAll(/(?:src|href)="\.\/([^"]+)"/g)]
        : name.endsWith(".css")
          ? [...content.matchAll(/url\((?!data:)([^)"']+)\)/g)]
          : name.endsWith(".js")
            ? [...content.matchAll(/(?:from\s*|import\s*\(?|register\(|stylesheet\()["']\.\/([^"']+)["']/g)]
            : name.endsWith(".webmanifest")
              ? JSON.parse(content).icons.map((icon) => [icon.src, icon.src])
              : [];
      for (const [, reference] of references)
        await follow(path.join(path.dirname(name), reference));
    }
    await follow("index.html");
    // The service worker keeps exactly what the page is made of (T-497): the
    // files index.html reaches, and the Wasm the generated glue loads by URL.
    const worker = await fs.readFile(path.join(output, "sw.js"), "utf8");
    const kept = [...worker.slice(worker.indexOf("const PAGE"), worker.indexOf("];")).matchAll(/"\.\/([^"]*)"/g)]
      .map(([, file]) => file || "index.html")
      .sort();
    // The one picture only a notification uses. Its request never passes
    // through the worker, so keeping a copy would serve nobody.
    const [, clear] = worker.match(/icon: "\.\/(icons\/[^"]+)"/);
    assert(staged.includes(clear), `${clear} is published`);
    const reached = [...visited, "pkg/mesimon_web_bg.wasm"].filter((name) => name !== "sw.js").sort();
    assert.deepEqual(kept, reached, "sw.js's PAGE is the page's files, no more and no fewer");
    for (const name of [
      "entry.css",
      "connection.js",
      "store.js",
      "shell.js",
      "compose.js",
      "sent.js",
      "mailbox.js",
      "starts.js",
      "edits.js",
      "notes.js",
      "notepad.js",
      "pictures.js",
      "markdown.js",
      "vendor/preact.module.js",
      "vendor/hooks.module.js",
      "vendor/htm.module.js",
      "fonts/plex-sans-latin.woff2",
      "fonts/plex-sans-hebrew-400.woff2",
      "fonts/plex-mono-500-latin.woff2",
      "sw.js",
      "manifest.webmanifest",
      "icons/icon-192.png",
      "icons/icon-512.png",
      "icons/maskable-512.png",
      "icons/apple-touch-icon.png",
    ])
      assert(visited.has(name), `${name} is not reachable from index.html`);
    for (const licence of ["vendor/LICENSE-preact", "vendor/LICENSE-htm", "fonts/OFL.txt"])
      await fs.access(path.join(output, licence));
    assert.equal(
      await fs.readFile(path.join(output, "pkg/mesimon_web_bg.wasm"), "utf8"),
      "wasm fixture",
    );
    assert(
      !(await fs.readdir(output)).some(
        (name) =>
          name.endsWith(".test.js") ||
          ["node_modules", "package.json"].includes(name),
      ),
    );
    assert.throws(
      () => execFileSync("sh", [stage, output, fixture], { stdio: "pipe" }),
      /Command failed/,
    );
  } finally {
    await fs.rm(scratch, { recursive: true, force: true });
  }
});

test("no deployable page script or HTML hard-codes Mac in user-facing strings", async () => {
  for (const name of await fs.readdir(source)) {
    if (!/\.(html|js)$/.test(name) || name.endsWith(".test.js") || name.endsWith(".mjs")) continue;
    const raw = await fs.readFile(path.join(source, name), "utf8");
    const strings = name.endsWith(".html")
      ? [raw.replace(/<!--[\s\S]*?-->/g, "")]
      : [...raw.replace(/^\s*\/\/.*$/gm, "").matchAll(/(["'`])(?:\\.|(?!\1)[^\\])*\1/g)].map((m) => m[0]);
    for (const s of strings) {
      assert(!/\bMac\b/.test(s), `${name} contains hard-coded "Mac" in ${s}`);
    }
  }
});
