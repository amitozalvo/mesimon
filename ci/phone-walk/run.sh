#!/usr/bin/env bash
# The phone walk in one command: a sandbox of its own (relay, PostgreSQL, a
# mesimon host on the demo board), the shaper on the page's address, the
# scripted walk on both engines and three networks, then the replay.
#
#   ci/phone-walk/run.sh             up, walk, replay; the sandbox stays up
#   ci/phone-walk/run.sh walk [args] the walk alone (walk.mjs's flags)
#   ci/phone-walk/run.sh replay      the replay alone (no sandbox needed)
#   ci/phone-walk/run.sh down        stop this walk's sandbox, delete its volumes
#   ci/phone-walk/run.sh live        real agents: shaper, live.py up, then
#                                    drive.mjs in the foreground (Ctrl-C ends it;
#                                    then live.py down --dir <its run>)
#
# Results: target/phone-walk/<time>/ (walk.json, frames-*.json, shots/, video/).
# The agents are ci/sandbox.sh's: the scripted stand-in unless a Claude token
# file is there, which this script never creates.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE=$ROOT/ci/phone-walk
export COMPOSE_PROJECT_NAME=${COMPOSE_PROJECT_NAME:-mesimon-phone-walk}
# The page keeps its address (the relay's WEB_ORIGIN); the relay itself is
# published one port over and the shaper takes the address.
export MESIMON_SANDBOX_PORT=${MESIMON_SANDBOX_PORT:-8454}
export MESIMON_SANDBOX_PUBLISH=${MESIMON_SANDBOX_PUBLISH:-1$MESIMON_SANDBOX_PORT}
CONTROL=${PHONE_WALK_CONTROL:-18455}
OUT=${PHONE_WALK_OUT:-$ROOT/target/phone-walk/$(date +%Y%m%d-%H%M%S)}

[ -d "$ROOT/web/mesophon/node_modules/playwright" ] ||
    { echo "phone-walk: run npm ci in web/mesophon first" >&2; exit 1; }

shaper() {
    # The run's folder, even with a shaper already up: `live` tees into it.
    mkdir -p "$OUT"
    chmod 700 "$OUT"
    if curl -sf "http://127.0.0.1:$CONTROL/state" >/dev/null; then return; fi
    SHAPER_QUIET=1 node "$HERE/shaper.mjs" --listen "$MESIMON_SANDBOX_PORT" \
        --upstream "127.0.0.1:$MESIMON_SANDBOX_PUBLISH" --control "$CONTROL" >"$OUT/shaper.log" 2>&1 &
    SHAPER=$!
    trap 'kill $SHAPER 2>/dev/null || true' EXIT
    for _ in $(seq 50); do curl -sf "http://127.0.0.1:$CONTROL/state" >/dev/null && return; sleep 0.1; done
    echo "phone-walk: the shaper did not start ($OUT/shaper.log)" >&2
    exit 1
}

case "${1:-all}" in
    all)
        "$ROOT/ci/sandbox.sh" up
        shaper
        node "$HERE/walk.mjs" --out "$OUT" --control "$CONTROL"
        node "$HERE/replay.mjs" --out "$OUT/replay"
        echo "phone-walk: $OUT"
        ;;
    walk) shift; shaper; node "$HERE/walk.mjs" --out "$OUT" --control "$CONTROL" "$@" ;;
    replay) shift; node "$HERE/replay.mjs" --out "$OUT/replay" "$@" ;;
    down) "$ROOT/ci/sandbox.sh" compose down -v ;;
    live)
        # live.py runs its own compose project; the shaper must be up before
        # its daemon signs in, or Remote Control waits on a closed address.
        export COMPOSE_PROJECT_NAME=mesimon-phone-live
        shaper
        # The run's JSON has its pairing link: the file is its owner's alone
        # before anything is in it.
        install -m 600 /dev/null "$OUT/run.json"
        python3 -B "$HERE/live.py" up | tee "$OUT/run.json"
        node "$HERE/drive.mjs" --out "$OUT" --control "$CONTROL"
        ;;
    *) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//' >&2; exit 2 ;;
esac
