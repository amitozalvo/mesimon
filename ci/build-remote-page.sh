#!/bin/sh
# Build the Remote Control page of one commit, to the same bytes anywhere.
#
# Usage: ci/build-remote-page.sh COMMIT NEW_DESTINATION
#
# Needs git and Docker. NEW_DESTINATION gets page/ (the files a relay serves),
# manifest.sha256 (their hashes) and root (the page's fingerprint, the
# manifest's own hash); the fingerprint is also printed.
#
# The source is the commit, never the working tree, and so is the recipe: its
# pinned image and tools (ci/remote-page/recipe.env) and its build script. A
# commit from before the recipe cannot be built this way. Nothing from the
# commit runs outside the container.
set -eu
die() { echo "error: $1" >&2; exit 1; }
[ $# -eq 2 ] || die "usage: ci/build-remote-page.sh COMMIT NEW_DESTINATION"
case $1 in ''|-*) die "'$1' is not a commit" ;; esac
case $2 in /*) out=$2 ;; *) out=$PWD/$2 ;; esac
[ ! -e "$out" ] || die "$out already exists"
cd "$(dirname "$0")/.."
commit=$(git rev-parse --verify --quiet "$1^{commit}") || die "this repository has no commit $1"
image=$(git show "$commit:ci/remote-page/recipe.env" 2>/dev/null | sed -n 's/^IMAGE=//p')
[ -n "$image" ] || die "$commit has no recipe (ci/remote-page/recipe.env)"
printf '%s\n' "$image" | grep -Eqx 'rust@sha256:[0-9a-f]{64}' || die "the recipe's image is not pinned: $image"

work=$(mktemp -d "${TMPDIR:-/tmp}/remote-page.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM
# A checkout's line-ending settings would otherwise reach the archive.
git -c core.autocrlf=false -c core.eol=lf archive --format=tar "$commit" > "$work/source.tar"
echo "building the page of $commit" >&2
# No mounts and no -e: the source goes in as a tar and the page comes out as one.
docker run --rm -i --platform linux/amd64 "$image" sh -ec '
    mkdir /tmp/source
    tar -xf - -C /tmp/source
    sh /tmp/source/ci/remote-page/build.sh /tmp/source /tmp/out >&2
    tar -cf - -C /tmp/out .
' < "$work/source.tar" > "$work/out.tar" || die "the build failed"

# What came back is only an archive until it is checked here: files and folders
# alone, under the three names, so nothing is unpacked through a link or out
# of the folder. Then the page itself, against the manifest it came with.
tar -tvf "$work/out.tar" > "$work/kinds" && tar -tf "$work/out.tar" > "$work/names" || die "the build's output is not an archive"
! grep -qv '^[-d]' "$work/kinds" || die "the build's output holds something other than files"
part='[A-Za-z0-9_][A-Za-z0-9._-]*'
! grep -Eqvx "\\./|\\./root|\\./manifest\\.sha256|\\./page/($part/)*($part)?" "$work/names" ||
    die "the build's output holds an unexpected name"
mkdir "$work/out"
tar -xf "$work/out.tar" -C "$work/out"
root=$(sh ci/remote-page/manifest.sh "$work/out/page" "$work/manifest" -) || die "the build's page cannot be listed"
cmp -s "$work/manifest" "$work/out/manifest.sha256" && [ "$root" = "$(cat "$work/out/root")" ] ||
    die "the build's page is not the one its manifest names"
mkdir -p "$(dirname "$out")"
mv "$work/out" "$out"
echo "$root"
