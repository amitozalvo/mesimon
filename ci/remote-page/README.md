# The Remote Control page, built the same everywhere

A relay serves the page in `web/mesophon`, with its Wasm from `crates/mesimon-web`. These files
build it to the same bytes on any machine, so anyone can compare a live address with the public
source. What a match means, and does not, is in `docs/REMOTE-CONTROL.md` ("Check the page").

| File | What it does |
|---|---|
| `../build-remote-page.sh COMMIT OUT` | Builds one commit in the pinned image. Every published page comes from it |
| `../check-remote-page.py` | Compares a live address with a published page |
| `recipe.env` | The pinned image, compiler and wasm-bindgen |
| `build.sh SOURCE OUT` | The build itself, inside that image |
| `manifest.sh PAGE MANIFEST [LIST]` | The canonical manifest and fingerprint of a directory |
| `files.txt` | The page's files, exactly. `web/mesophon/assets.test.js` keeps it true |

`ci/build-mesophon.sh` stays the quick build for local work; its bytes differ by machine and are
never published.

## Building

`OUT` gets `page/` (what a relay serves), `manifest.sha256` and `root`, the page's fingerprint.
The source and the recipe are the commit's, so uncommitted work never enters.

An image build that cannot start Docker runs `ci/remote-page/build.sh` in a stage on
`recipe.env`'s `IMAGE`, with `--platform=linux/amd64`. The page does not depend on the serving
architecture: build it once and copy the same `page/` into every image. Copy the files with new
times, never a fixed one, because the page's service worker tells builds apart by `Last-Modified`.

A new version number alone changes the Wasm, so every release has a fingerprint of its own.
"The same page" means the same fingerprint, not that no page file was edited.

## The published records

They live under `remote-page/` in `amitozalvo/mesimon-releases`. Tab-separated, one header line,
rows only ever added at the end.

| File | Row | Means |
|---|---|---|
| `<root>.sha256` | | The page's manifest |
| `published.tsv` | `when root commit tag` | The page can be rebuilt from this commit |
| `verified-live.tsv` | `when origin root image` | A whole check of this address passed at this time |

- `when` is UTC (`2026-12-26T12:00:00Z`), `root` the 64 hex digits, `commit` all 40.
- `tag` is `remote-page-` and the root's first 16 digits, on that commit here. It never moves.
- A root has one row in `published.tsv`. A later commit that builds the same page adds none.
- A published page may never have been served. Only `verified-live.tsv` says an address passed,
  and only for that moment.

Before a page is published, `check-remote-page.py ORIGIN --manifest FILE --root HEX` holds an
address to a local manifest, and says so instead of claiming a published one.

Checks: `python3 -B ci/remote_page_test.py`, then two builds of one commit with equal roots.
