#!/bin/sh
# Write a served page's canonical manifest, and print its fingerprint.
#
# Usage: ci/remote-page/manifest.sh PAGE_DIRECTORY MANIFEST [LIST]
#
# The manifest is `shasum -a 256` output for every file, by relative path in
# LC_ALL=C order; the fingerprint is the SHA-256 of the manifest. The files
# must be exactly LIST (default: files.txt here). `-` takes the directory as
# it is, for a page from another version, whose list this one does not know.
set -eu
LC_ALL=C
export LC_ALL
die() { echo "error: $1" >&2; exit 1; }
[ $# -eq 2 ] || [ $# -eq 3 ] || die "usage: ci/remote-page/manifest.sh PAGE_DIRECTORY MANIFEST [LIST]"
list=${3:-$(dirname "$0")/files.txt}
if command -v sha256sum >/dev/null 2>&1; then sum=sha256sum; else sum="shasum -a 256"; fi

odd=$(cd "$1" && find . ! -type d ! -type f)
[ -z "$odd" ] || die "not a regular file: $odd"
files=$(cd "$1" && find . -type f | sed 's|^\./||' | sort)
[ -n "$files" ] || die "$1 holds no files"
# The checker takes these names alone, so no name needs quoting anywhere.
odd=$(printf '%s\n' "$files" | grep -Ev '^[A-Za-z0-9_][A-Za-z0-9._-]*(/[A-Za-z0-9_][A-Za-z0-9._-]*)*$' || true)
[ -z "$odd" ] || die "a name the manifest cannot carry: $odd"
if [ "$list" != - ]; then
    printf '%s\n' "$files" | diff "$list" - >&2 ||
        die "the page's files are not the ones $list names (< missing, > not listed)"
fi
# shellcheck disable=SC2086 # names without spaces, checked above; sum is two words
(cd "$1" && $sum $files) > "$2"
$sum < "$2" | cut -c1-64
