#!/bin/sh
# Build the Remote Control page from a clean source tree, inside the image
# recipe.env names, on linux/amd64. ci/build-remote-page.sh runs it there; an
# image build runs it in a stage on that same base.
#
# Usage: ci/remote-page/build.sh SOURCE NEW_DESTINATION
#
# NEW_DESTINATION gets page/ (the served files), manifest.sha256 and root.
# The compiler's host is part of the Wasm's bytes, so another platform or
# toolchain is refused rather than built to a different fingerprint.
set -eu
die() { echo "error: $1" >&2; exit 1; }
[ $# -eq 2 ] || die "usage: ci/remote-page/build.sh SOURCE NEW_DESTINATION"
source=$(cd "$1" && pwd -P)
[ ! -e "$2" ] || die "$2 already exists"
recipe() { sed -n "s/^$1=//p" "$source/ci/remote-page/recipe.env"; }

# The source first: a leftover pkg/ would be staged beside the new one.
[ ! -e "$source/web/mesophon/pkg" ] || die "web/mesophon/pkg exists: this needs a clean source tree"
bindgen=$(recipe WASM_BINDGEN)
locked=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/"/, "", $3); print $3 }' "$source/Cargo.lock")
[ -n "$bindgen" ] && [ "$locked" = "$bindgen" ] ||
    die "Cargo.lock locks wasm-bindgen ${locked:-nowhere}, and recipe.env pins ${bindgen:-nothing}"

# Nothing inherited may reach the compiler: flags, wrappers, profiles, homes.
rustup_home=${RUSTUP_HOME:-}
for name in $(env | sed -n 's/^\([A-Z0-9_]*\)=.*/\1/p'); do
    case $name in CARGO*|RUST*) unset "$name" ;; esac
done
[ -z "$rustup_home" ] || export RUSTUP_HOME="$rustup_home"

cd "$source"
[ "$(uname -s) $(uname -m)" = "Linux x86_64" ] || die "the page is built on linux/amd64; run ci/build-remote-page.sh"
rustc=$(recipe RUSTC)
case "$(rustc -V)" in "rustc $rustc "*) ;; *) die "rustc $rustc is needed, found $(rustc -V)" ;; esac

# One fixed place, so no path here varies between two builds.
work=/tmp/remote-page-work
mkdir "$work" "$work/cargo" "$2"
export CARGO_HOME="$work/cargo" CARGO_TARGET_DIR="$work/target"
rustup target add wasm32-unknown-unknown

# An array under --config joins .cargo/config.toml's own, which carries the
# getrandom backend; RUSTFLAGS would replace it.
cargo build --locked --release -p mesimon-web --target wasm32-unknown-unknown --config \
    "target.wasm32-unknown-unknown.rustflags=[\"--remap-path-prefix=$CARGO_HOME=/cargo\",\"--remap-path-prefix=$source=/mesimon\",\"--remap-path-prefix=$(rustc --print sysroot)=/rust\"]"

# The release archive, not `cargo install`: the two stamp the Wasm differently.
name="wasm-bindgen-$bindgen-x86_64-unknown-linux-musl"
curl -fsSL --proto '=https' --proto-redir '=https' --retry 3 -o "$work/bindgen.tar.gz" \
    "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$bindgen/$name.tar.gz"
echo "$(recipe WASM_BINDGEN_SHA256)  $work/bindgen.tar.gz" | sha256sum -c - ||
    die "the wasm-bindgen $bindgen archive is not the one recipe.env pins"
tar -xzf "$work/bindgen.tar.gz" -C "$work"
"$work/$name/wasm-bindgen" --target web --out-dir web/mesophon/pkg \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/mesimon_web.wasm"

# Staging copies, so every file's time is this build's. Keep it that way: the
# page's service worker tells one build from another by Last-Modified.
sh ci/stage-mesophon.sh "$2/page"
chmod -R a+rX,go-w "$2/page"
sh ci/remote-page/manifest.sh "$2/page" "$2/manifest.sha256" > "$2/root"
echo "the page's fingerprint is $(cat "$2/root")"
