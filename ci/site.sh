#!/usr/bin/env bash
# Build mesimon.dev into dist/site, and with --publish put it on the web.
#
# GitHub Pages serves the site from the root of amitozalvo/mesimon-releases'
# main branch: the same repo and branch that already carry the released
# install.sh. So https://mesimon.dev/install.sh is the released installer byte
# for byte, and this script never publishes install.sh — ci/release.sh does,
# after each release, so the installer never runs ahead of the binaries it
# names. The page's source is site/; the fonts, the demo GIFs and the icon are
# copied in from where the repo already keeps them.
#
# Usage:  ci/site.sh                     build dist/site and check it
#         ci/site.sh --publish [label]   build, check, publish every changed file
#
# Preview the build with `open dist/site/index.html`. ci/release.sh runs the
# build in a dry run and publishes after the release.

set -euo pipefail
. "$(dirname "$0")/publish-lib.sh"
publish_init "$PWD" "$@"
cd "$(dirname "$0")/.."

# The same public repo as DIST_REPO in ci/release.sh.
DIST_REPO="amitozalvo/mesimon-releases"
# Every page that tells a person how to install says exactly this.
ONE_LINER="curl -fsSL https://mesimon.dev/install.sh | sh -s -- --interactive"

die() { echo "error: $1" >&2; [ $# -gt 1 ] && echo "  fix: $2" >&2; exit 1; }

publish=0
label="site"
if [ "${1:-}" = "--publish" ]; then
  publish=1
  label="${2:-site}"
elif [ $# -gt 0 ]; then
  die "usage: ci/site.sh [--publish [label]]"
fi

# Every page, by its path under site/; each is served at its directory.
pages="index.html relay/index.html relay/thanks/index.html"

out=dist/site
rm -rf "$out"
mkdir -p "$out/fonts"
for p in $pages; do
  mkdir -p "$out/$(dirname "$p")"
  cp "site/$p" "$out/$p"
done
cp site/style.css site/site.js site/CNAME site/.nojekyll site/robots.txt site/sitemap.xml "$out/"
cp assets/demo.gif "$out/demo.gif"
for f in hands-on.gif crown.gif crown-page.gif needs-you.gif cost.gif pull-requests.gif agent.gif columns.gif tiers.png; do
  cp "assets/demo/$f" "$out/$f"
done
cp assets/intro-en-dark.svg assets/intro-en-light.svg "$out/"
cp assets/demo/remote.png assets/demo/remote-conversation.png "$out/"
cp assets/mascot/resting.png "$out/favicon.png"
cp site/og.png "$out/og.png"
for f in plex-sans-latin.woff2 plex-sans-hebrew-500.woff2 plex-mono-400-latin.woff2 OFL.txt; do
  cp "web/mesophon/fonts/$f" "$out/fonts/"
done

# Every relative reference resolves inside the build, from the file that makes
# it; a reference to a directory resolves to its index.html.
local_refs() { grep -vE '^(https?:|#|mailto:)' || true; }
for p in $pages; do
  dir="$out/$(dirname "$p")"
  for r in $(grep -oE '(href|src|srcset)="[^"]+"' "site/$p" | sed -E 's/^[a-z]+="//; s/"$//' | local_refs); do
    r="${r%%#*}"
    [ -f "$dir/$r" ] || [ -f "$dir/$r/index.html" ] || die "site/$p refers to $r, which the build does not have"
  done
done
# A social card names its picture by its absolute address; it is a file of the build too.
for p in $pages; do
  for r in $(grep -oE 'og:image" content="https://mesimon\.dev/[^"]+"' "site/$p" | sed -E 's|^.*mesimon\.dev/||; s/"$//'); do
    [ -f "$out/$r" ] || die "site/$p names https://mesimon.dev/$r as its card picture, which the build does not have"
  done
done
for r in $(grep -oE 'url\([^)]+\)' site/style.css | sed -E 's/^url\(//; s/\)$//' | local_refs); do
  [ -f "$out/$r" ] || die "site/style.css refers to $r, which the build does not have"
done

for f in README.md docs/USING.md ci/releases-readme.md install.sh site/index.html; do
  grep -qF "$ONE_LINER" "$f" || die "$f does not give the install line" "use: $ONE_LINER"
done
[ "$(cat "$out/CNAME")" = "mesimon.dev" ] || die "site/CNAME must name mesimon.dev"

# The crawlers that feed the web filters' classifiers read the sitemap: it names
# every page a search may show and no other, so a noindex page stays out of it.
listed=$(grep -oE '<loc>[^<]+</loc>' site/sitemap.xml | sed -E 's|^<loc>https://mesimon\.dev/||; s|</loc>$||')
for p in $pages; do
  d="$(dirname "$p")/"; [ "$d" = "./" ] && d=""
  if grep -q 'name="robots" content="noindex"' "site/$p"; then
    ! grep -qxF "$d" <<<"$listed" || die "site/sitemap.xml lists $p, which is noindex"
  else
    grep -qxF "$d" <<<"$listed" || die "site/sitemap.xml does not list $p" "add <url><loc>https://mesimon.dev/$d</loc></url>"
  fi
done
for d in $listed; do
  [ -f "$out/${d}index.html" ] || die "site/sitemap.xml lists https://mesimon.dev/$d, which the build does not have"
done
grep -qxF "Sitemap: https://mesimon.dev/sitemap.xml" site/robots.txt || die "site/robots.txt does not name the sitemap"

echo "built $out ($(find "$out" -type f | wc -l | tr -d ' ') files, $(du -sh "$out" | cut -f1))"
[ "$publish" = "1" ] || exit 0

command -v gh >/dev/null || die "the GitHub CLI is required to publish" "brew install gh"
command -v jq >/dev/null || die "jq is required to publish" "brew install jq"
tree=$(mktemp)
trap 'rm -f "$tree"' EXIT
# HEAD follows the default branch, which also receives the contents API's PUTs.
# Only a complete tree can tell us that a path is new.
gh api "repos/$DIST_REPO/git/trees/HEAD?recursive=1" --jq '
  if .truncated == false then
    INDEX(.tree[] | select(.type == "blob"); .path) | map_values(.sha)
  else error("incomplete GitHub tree") end' > "$tree"
(cd "$out" && find . -type f | sed 's|^\./||' | sort) | while IFS= read -r rel; do
  existing=$(jq -er --arg path "$rel" '.[$path] // ""' "$tree")
  ci/publish-file.sh "$DIST_REPO" "$out/$rel" "$rel" "sync $rel ($label)" "$existing"
done
echo "published the site to $DIST_REPO; Pages serves it at https://mesimon.dev within a minute or two"
