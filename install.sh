#!/usr/bin/env sh
# mesimon installer.
#
#   curl -fsSL https://mesimon.dev/install.sh | sh
#
# Re-running this IS the update: it replaces the binary at the same path, and a
# running board notices the new mtime and offers `update ready (U reloads)`.
# If no board is open, the next one restarts the stale daemon by itself.
#
#   sh install.sh                          install or update
#   sh install.sh --channel unstable       follow the unstable channel (and keep following it)
#   sh install.sh --version v0.1.0-alpha.1 pin a version
#   PREFIX=~/bin sh install.sh             install somewhere else
#
# It never replaces a newer mesimon with an older one: on an unstable build,
# --channel stable records the choice and waits for a stable release that
# passes it. Only --version installs an older one, and then nothing promises
# that a board the newer build used still works (docs/USING.md).
#
# Binaries are published from a separate public repo, so there is no GitHub
# account, login, or invite involved. mesimon.dev serves this file from that
# repo's main branch (ci/site.sh), and the source, at amitozalvo/mesimon, is
# not needed to run mesimon.

set -eu

REPO="amitozalvo/mesimon-releases"
PREFIX="${PREFIX:-}"
VERSION=""
CHANNEL="stable"
CHANNEL_SET=0
INTERACTIVE=1
MODIFY_PATH=1

usage() {
  cat <<'USAGE'
Usage: sh install.sh [options]

  --channel stable|unstable  Set the release channel (default: stable).
  --version TAG              Install a specific release.
  --prefix DIR               Install in DIR (default: $HOME/.local/bin).
  --no-interactive            Skip the prompt to open Mesimon.
  --no-modify-path            Skip changes to shell startup files.
  -h, --help                  Show this help.

Set CI or MESIMON_NONINTERACTIVE to a nonempty value to skip the prompt.
Use sh -s -- [options] when piping the installer to sh.
USAGE
}

while [ $# -gt 0 ]; do
  case "$1" in
    --version) VERSION="${2:-}"; shift 2 ;;
    --channel) CHANNEL="${2:-}"; CHANNEL_SET=1; shift 2 ;;
    --prefix)  PREFIX="${2:-}"; shift 2 ;;
    --no-interactive) INTERACTIVE=0; shift ;;
    --no-modify-path) MODIFY_PATH=0; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

die() { echo "error: $1" >&2; [ $# -gt 1 ] && echo "  fix: $2" >&2; exit 1; }

if [ -z "$PREFIX" ]; then
  [ -n "${HOME:-}" ] || die "your home directory is not set" \
    "set HOME or use --prefix with a directory you can write to"
  PREFIX="$HOME/.local/bin"
fi
case "$PREFIX" in /*) ;; *) PREFIX="$(pwd)/$PREFIX" ;; esac

case "$CHANNEL" in
  stable|unstable) ;;
  *) die "unknown channel: $CHANNEL" "use --channel stable or --channel unstable" ;;
esac

# --- preconditions, each with the exact line that fixes it -------------------

# One asset per platform. The Linux builds are static musl, so one binary
# runs on every distro — and under WSL2, which is the way in on Windows.
os="$(uname -s)"
arch="$(uname -m)"
case "$os/$arch" in
  Darwin/arm64)               target="aarch64-apple-darwin" ;;
  Linux/x86_64)               target="x86_64-unknown-linux-musl" ;;
  Linux/aarch64|Linux/arm64)  target="aarch64-unknown-linux-musl" ;;
  *) die "no published build for $os $arch (published: macOS arm64, Linux x86_64 and aarch64)" \
       "build from source instead — ask for access to the repo" ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is required" \
  "$([ "$os" = Darwin ] && echo 'it ships with macOS — check your PATH' || echo 'sudo apt install curl')"

command -v git >/dev/null 2>&1 || die "git is required" \
  "$([ "$os" = Darwin ] && echo 'xcode-select --install' || echo 'sudo apt install git')"

# Report detection only. The board resolves new tickets in its launch environment.
found=""
missing=""
for agent in claude codex agy; do
  name=$agent
  if [ "$agent" = claude ]; then name="Claude Code"; fi
  if command -v "$agent" >/dev/null 2>&1; then
    found="${found:+$found, }$name"
  else
    missing="${missing:+$missing and }$name"
  fi
done
case "$missing" in
  "") echo "note: found $found." ;;
  *" and "*) if [ -n "$found" ]; then
      echo "note: found $found. $missing are not on your PATH."
    else
      echo "note: no agents found on your PATH (Claude Code, codex, agy)."
    fi ;;
  *) echo "note: found $found. $missing is not on your PATH." ;;
esac

# --- resolve the version ------------------------------------------------------

tmp="$(mktemp -d)"
cleanup_download() {
  if [ -n "$tmp" ]; then
    rm -rf "$tmp"
    tmp=
  fi
}
trap cleanup_download EXIT
trap 'cleanup_download; exit 130' INT TERM

# Semver precedence of two versions: the numbers, then a prerelease below its
# release, its dot-separated fields compared as numbers when both are digits
# and as text otherwise. Plain awk, because `sort -V` is missing from busybox
# and ranks v0.1.0 below v0.1.0-beta.1 in GNU's.
CMP='
    function cmp(a, b,   x, y, xs, ys, n, m, i, p, q) {
      sub(/^v/, "", a); sub(/^v/, "", b)
      p = index(a, "-"); q = index(b, "-")
      x = p ? substr(a, 1, p - 1) : a; y = q ? substr(b, 1, q - 1) : b
      split(x, xs, "."); split(y, ys, ".")
      for (i = 1; i <= 3; i++) if (xs[i] + 0 != ys[i] + 0) return xs[i] + 0 < ys[i] + 0 ? -1 : 1
      if (!p || !q) return (!p) - (!q)
      n = split(substr(a, p + 1), xs, "."); m = split(substr(b, q + 1), ys, ".")
      for (i = 1; i <= n && i <= m; i++) {
        if (xs[i] == ys[i]) continue
        if (xs[i] ~ /^[0-9]+$/ && ys[i] ~ /^[0-9]+$/) return xs[i] + 0 < ys[i] + 0 ? -1 : 1
        if (xs[i] ~ /^[0-9]+$/) return -1
        if (ys[i] ~ /^[0-9]+$/) return 1
        return xs[i] < ys[i] ? -1 : 1
      }
      return n < m ? -1 : n > m
    }
'

# The highest of the tags on stdin, one per line, that $CHANNEL takes. A
# stable release is tagged v<version>; an unstable one unstable-<version>, a
# version with an `unstable` pre-release field (T-946), which every installer
# served since T-877 (2026-10-22) skips. Stable takes stable alone; unstable takes
# both, and the higher wins. A tag that is no version, or whose prefix and
# version disagree, is skipped.
highest_tag() {
  awk -v channel="$CHANNEL" "$CMP"'
    {
      ver = $0; un = sub(/^unstable-/, "", ver)
      if (!un) sub(/^v/, "", ver)
      if (ver !~ /^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$/) next
      p = index(ver, "-")
      says = p && index("." substr(ver, p + 1) ".", ".unstable.") > 0
      if (says != un || (un && channel != "unstable")) next
      if (best == "" || cmp(ver, bestver) > 0) { best = $0; bestver = ver }
    }
    END { if (best != "") print best }
  '
}

# The version a tag names: v<version> or unstable-<version>.
tag_version() { printf '%s\n' "$1" | sed -E 's/^(unstable-|v)//'; }

# An explicit --channel is a choice the machine keeps (T-946), saved by the
# mesimon binary's own preference writer — never JSON written from here.
# Asked of the binary about to be installed before it replaces anything, or
# of the installed one when it stays. A default channel records nothing.
record_channel() {
  [ "$CHANNEL_SET" = 1 ] || return 0
  # The binary reads the file back and exits 0 only with the word saved; its
  # answer must also name the channel asked for, so a different saved
  # choice is never taken for this one.
  if said="$("$1" channel "$CHANNEL" 2>&1)"; then
    case "$said" in "follows $CHANNEL"*) return 0 ;; esac
  fi
  die "the $CHANNEL channel could not be recorded: ${said:-no answer}" \
    "nothing was replaced; fix that and run this again"
}

# Shell startup files are user code. Write a guarded line without running
# them, and use the same line on every install so it can be recognized.
add_path_to() {
  if [ -f "$1" ] && grep -Fqx -e "$path_line" -e "$path_command" -- "$1" 2>/dev/null; then
    return
  fi
  if { { [ ! -e "$1" ] && [ ! -L "$1" ]; } || { [ -f "$1" ] && [ -r "$1" ] && [ -w "$1" ]; }; } &&
    ( mkdir -p "$(dirname "$1")" && printf '\n%s\n' "$path_line" >> "$1" ) 2>/dev/null; then
    printf 'Added Mesimon to PATH in %s.\n' "$1"
  else
    printf 'Could not write to %s. Add this line there to put Mesimon on PATH:\n  %s\n' "$1" "$path_line"
  fi
}

set_up_path() {
  shell_path=${SHELL:-/bin/sh}
  shell_name=${shell_path##*/}
  shell_mode=-i
  # A literal prefix needs quoting for the user's shell. Keep the default
  # relative to HOME so the same line works if the home directory moves.
  if [ -n "${HOME:-}" ] && [ "$PREFIX" = "$HOME/.local/bin" ]; then
    path_dir='"$HOME/.local/bin"'
    path_command='export PATH="$HOME/.local/bin:$PATH"'
  else
    escaped_prefix=$PREFIX
    if [ "$shell_name" = fish ]; then
      escaped_prefix=$(printf '%s\n' "$escaped_prefix" | sed 's/\\/\\\\/g')
    fi
    path_dir="'$(printf '%s\n' "$escaped_prefix" | sed "s/'/'\\\\''/g")'"
    path_command="export PATH=$path_dir:\"\$PATH\""
  fi
  needs_path=0
  case ":$PATH:" in *":$PREFIX:"*) return ;; esac
  needs_path=1
  if [ "$shell_name" = fish ]; then
    path_command="fish_add_path --path $path_dir"
    path_line=$path_command
  else
    path_line="case \":\$PATH:\" in *:$path_dir:*) ;; *) $path_command ;; esac"
  fi
  [ "$MODIFY_PATH" = 1 ] || return 0
  echo
  if [ ! -d "${HOME:-}" ]; then
    printf 'Could not find your home directory to save PATH. Add this line to your shell startup file:\n  %s\n' "$path_line"
    return
  fi
  case "$shell_name" in
    zsh) add_path_to "${ZDOTDIR:-$HOME}/.zshrc" ;;
    bash)
      add_path_to "$HOME/.bashrc"
      # A login bash reads only the first one of these and need not source .bashrc.
      login_rc=$HOME/.profile
      for rc in "$HOME/.bash_profile" "$HOME/.bash_login"; do
        if [ -f "$rc" ]; then login_rc=$rc; break; fi
      done
      add_path_to "$login_rc"
      ;;
    fish) add_path_to "${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish" ;;
    *) add_path_to "$HOME/.profile"; shell_mode=-il ;;
  esac
}

finish_install() {
  cleanup_download
  set_up_path
  echo
  # Read from the terminal even when stdin carries the installer script.
  # Use the actual pty for macOS event polling (T-903).
  if [ "$INTERACTIVE" = 1 ] && [ -z "${CI:-}${MESIMON_NONINTERACTIVE:-}" ] && [ -t 1 ] &&
    ( : </dev/tty ) 2>/dev/null && { terminal=$(tty <&3); } 3<&1; then
    if [ "$needs_path" = 1 ] && [ -x "$shell_path" ]; then
      printf 'After you quit, a new %s prompt here will have Mesimon on PATH.\n' "$shell_name"
      echo 'Type exit to return to your original shell.'
    fi
    echo 'Press Enter to open Mesimon'
    if IFS= read -r reply <"$terminal" && [ -z "$reply" ]; then
      if [ "$needs_path" = 1 ]; then export PATH="$PREFIX:$PATH"; fi
      # tmux needs to write to fd 0 as well. A board error still leaves the
      # installed command available in the shell below.
      "$PREFIX/mesimon" <>"$terminal" || :
      if [ "$needs_path" = 1 ] && [ -x "$shell_path" ]; then
        exec "$shell_path" "$shell_mode" <>"$terminal"
      fi
    fi
    if [ "$needs_path" = 1 ]; then
      printf 'To use Mesimon in your current shell, run:\n  %s\n' "$path_command"
    fi
  else
    if [ "$needs_path" = 1 ]; then
      printf 'To use Mesimon in your current shell, run:\n  %s\n\n' "$path_command"
    fi
    echo 'next:  mesimon doctor      check your environment'
    echo '       mesimon             open Mesimon'
  fi
}

if [ -z "$VERSION" ]; then
  # NOT /releases/latest — that endpoint skips prereleases, and every alpha is
  # one, so it would 404 until the first stable build. The list endpoint
  # includes them, ordered by the date of the commit each tag names, which two
  # releases can share: beta.10 came back third on 2026-10-19. So every tag is
  # read, and the highest is the one installed, never the first.
  listing="$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=100" 2>/dev/null || true)"
  VERSION="$(printf '%s\n' "$listing" \
    | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' \
    | sed -E 's/.*"([^"]*)"$/\1/' \
    | highest_tag)"
  # A hundred unstable releases newer than the last stable fill the page; the
  # stable marker release.sh keeps (LATEST, one line naming it) answers then.
  # Only on an answer shaped like a listing, its first non-blank character
  # `[`: an error object (a rate limit's) is not a page without stable
  # releases. Not a JSON check beyond that.
  first="$(printf '%s' "$listing" | tr -d '[:space:]' | cut -c1)"
  if [ -z "$VERSION" ] && [ "$CHANNEL" = stable ] && [ "$first" = "[" ]; then
    VERSION="$(curl -fsSL "https://raw.githubusercontent.com/$REPO/main/LATEST" 2>/dev/null \
      | head -n 1 | tr -d '[:space:]' | highest_tag)"
  fi
  [ -n "$VERSION" ] || die "could not find a published $CHANNEL release on $REPO" \
    "check https://github.com/$REPO/releases"
  # Never a step back (T-946): a mesimon already here that is newer than the
  # newest release of this channel stays, as the board's own updater keeps
  # it. One whose version cannot be read is not replaced on a guess. Only
  # --version installs over either.
  if [ -e "$PREFIX/mesimon" ]; then
    have="$("$PREFIX/mesimon" --version 2>/dev/null | awk '{print $2}' || true)"
    printf '%s\n' "$have" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$' \
      || die "could not read the version of the mesimon at $PREFIX/mesimon" \
           "to replace it anyway: sh install.sh --version <tag> (see github.com/$REPO/releases)"
    want="$(tag_version "$VERSION")"
    if awk -v a="$want" -v b="$have" "$CMP"'BEGIN { exit !(cmp(a, b) < 0) }'; then
      record_channel "$PREFIX/mesimon"
      echo "mesimon $have is newer than the newest $CHANNEL release ($VERSION); keeping it"
      echo "  it updates once a newer $CHANNEL release is published"
      finish_install
      exit 0
    fi
  fi
fi

asset="mesimon-$VERSION-$target.tar.gz"
base="https://github.com/$REPO/releases/download/$VERSION"

echo "downloading $asset"
curl -fsSL -o "$tmp/$asset" "$base/$asset" \
  || die "could not download $asset" "check https://github.com/$REPO/releases"
curl -fsSL -o "$tmp/$asset.sha256" "$base/$asset.sha256" 2>/dev/null || true

# --- verify -------------------------------------------------------------------

if [ -s "$tmp/$asset.sha256" ]; then
  # The file is `shasum`'s `<hex>  <name>` line; coreutils' sha256sum reads it
  # unchanged, and every Linux has one of the two.
  if command -v sha256sum >/dev/null 2>&1; then
    sum="sha256sum -c"
  elif command -v shasum >/dev/null 2>&1; then
    sum="shasum -a 256 -c"
  else
    die "no sha256 tool to verify the download (need sha256sum or shasum)"
  fi
  ( cd "$tmp" && $sum "$asset.sha256" >/dev/null ) \
    || die "checksum mismatch on $asset — refusing to install" \
       "re-run; if it persists, the release asset is corrupt"
  echo "checksum ok"
else
  echo "note: no .sha256 published for this release; skipping verification"
fi

tar -xzf "$tmp/$asset" -C "$tmp"
unpacked="$tmp/mesimon-$VERSION-$target"
bin="$unpacked/mesimon"
[ -x "$bin" ] || die "the archive did not contain an executable" "report this with the release tag"

# Run it BEFORE installing: an arm64 Mac binary with a broken signature dies
# with "Killed: 9", and finding that out now beats finding out from a wedged
# board. On Linux this is the static binary proving it is one.
"$bin" --version >/dev/null || die "the downloaded binary would not run" \
  "report this with the output of: $bin --version"
record_channel "$bin"

# --- install ------------------------------------------------------------------

mkdir -p "$PREFIX"
# Same path every time, replaced atomically. Load-bearing: hook settings embed
# this absolute path per session, and the update offer watches its mtime.
mv "$bin" "$PREFIX/mesimon.new"
chmod +x "$PREFIX/mesimon.new"
mv "$PREFIX/mesimon.new" "$PREFIX/mesimon"

# tmux goes NEXT TO mesimon, under a name that will not shadow yours on PATH.
# mesimon prefers this sibling over whatever `tmux` means to your shell, so
# your own tmux, its version, and its config are left completely alone. Every
# published tarball carries one (Linux since T-1097); the guard keeps an
# older release installable.
if [ -x "$unpacked/mesimon-tmux" ]; then
  mv "$unpacked/mesimon-tmux" "$PREFIX/mesimon-tmux.new"
  chmod +x "$PREFIX/mesimon-tmux.new"
  mv "$PREFIX/mesimon-tmux.new" "$PREFIX/mesimon-tmux"
  echo "installed $("$PREFIX/mesimon-tmux" -V) -> $PREFIX/mesimon-tmux (mesimon's own; yours is untouched)"
fi

echo
echo "installed $("$PREFIX/mesimon" --version) -> $PREFIX/mesimon"

# The picture only after a successful install, on a UTF-8 terminal. Piped
# output and limited terminals keep the ordinary text. It is drawn in reverse
# video, so it wears the terminal's own two colours, dark or light, and has no
# block glyphs, which Terminal.app draws with lines between the rows (T-2182).
# The intro belongs to the first board (T-903).
case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
  *[Uu][Tt][Ff]-8*|*[Uu][Tt][Ff]8*) mascot_utf8=yes ;;
  *) mascot_utf8=no ;;
esac
if [ -t 1 ] && [ "${TERM:-dumb}" != dumb ] && [ "$mascot_utf8" = yes ]; then
  echo
# mascot:start
  esc=$(printf '\033')
  sed "s/[^ ]\{1,\}/${esc}[7m&${esc}[0m/g; s/#/ /g" <<'MESIMON_SHIN'
   ####  ###   ####
     #####      ###
   ##################
  #####■#######■######
  #########ᴗ##########
   ##################
MESIMON_SHIN
# mascot:end
  echo "  Mesimon is ready"
fi

finish_install
