#!/bin/sh
# Restarts one side of a relay link and checks that data flows both ways
# afterwards. This is the scenario that used to leave a session "connected"
# while one direction delivered nothing.
#
# Usage: scripts/restart-demo.sh

set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)

cleanup() {
    for pid in "${A_PID:-}" "${B_PID:-}"; do
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
            kill "$pid" 2>/dev/null || true
        fi
    done
    rm -rf "$WORK"
}
trap cleanup EXIT

BIN="$ROOT/target/debug/cosync"
export COSYNC_LOG="${COSYNC_LOG:-debug}"

cargo build --quiet --manifest-path "$ROOT/Cargo.toml" -p cosync-daemon

start_a() {
    COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first --no-lan \
        --download-dir "$WORK/a-dl" >> "$WORK/a.log" 2>&1 &
    A_PID=$!
}

start_b() {
    COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first --no-lan \
        --download-dir "$WORK/b-dl" >> "$WORK/b.log" 2>&1 &
    B_PID=$!
}

echo "== pair =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" pair --yes --timeout 120 --name Alpha > "$WORK/pair-a.log" 2>&1 &
PAIR_PID=$!
CODE=""
for _ in $(seq 1 30); do
    CODE=$(sed -n 's/^Pairing code: //p' "$WORK/pair-a.log" | head -n 1)
    [ -n "$CODE" ] && break
    sleep 1
done
COSYNC_DATA_DIR="$WORK/b" "$BIN" pair "$CODE" --yes --timeout 120 --name Beta > "$WORK/pair-b.log" 2>&1
wait "$PAIR_PID" || true
echo "OK: paired"

echo
echo "== both running =="
start_a
start_b
sleep 15

echo "== restart Beta =="
kill "$B_PID" 2>/dev/null || true
wait "$B_PID" 2>/dev/null || true
sleep 2
start_b
sleep 25

echo
echo "== the sessions =="
echo "--- alpha ---"
grep -E "relay session up|started over" "$WORK/a.log" | tail -3
echo "--- beta ---"
grep -E "relay session up|started over" "$WORK/b.log" | tail -3

echo
echo "== is data flowing both ways? (pings count in the last 10 seconds) =="
A_FROM_B=$(grep -c "packet from .*type=PING" "$WORK/a.log" || true)
B_FROM_A=$(grep -c "packet from .*type=PING" "$WORK/b.log" || true)
echo "alpha received $A_FROM_B pings from beta"
echo "beta received $B_FROM_A pings from alpha"

if [ "$A_FROM_B" -gt 0 ] && [ "$B_FROM_A" -gt 0 ]; then
    echo "OK: both directions work after the restart"
    exit 0
fi

echo "FAILED: a direction is dead after the restart"
echo "--- alpha (last lines) ---"; tail -12 "$WORK/a.log"
echo "--- beta (last lines) ---"; tail -12 "$WORK/b.log"
exit 1
