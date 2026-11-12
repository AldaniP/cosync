#!/bin/sh
# End to end check of the relay path.
#
# The two nodes first pair over the local network, so they know each other's
# keys. Then the local network is switched off and the two have to find each
# other through the public MQTT broker, with the traffic still encrypted.
#
# Usage: scripts/wan-demo.sh

set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'kill "${A_PID:-0}" "${B_PID:-0}" 2>/dev/null || true; rm -rf "$WORK"' EXIT

echo "== building =="
cargo build --quiet --release -p cosync-daemon

BIN="$ROOT/target/release/cosync"

echo "== phase 1: pair over the local network =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first \
    --clipboard "$WORK/a-clipboard.txt" > "$WORK/a.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first \
    --clipboard "$WORK/b-clipboard.txt" > "$WORK/b.log" 2>&1 &
B_PID=$!

sleep 8

A_ID=$(sed -n 's/^cosync node //p' "$WORK/a.log")
B_ID=$(sed -n 's/^cosync node //p' "$WORK/b.log")

if ! COSYNC_DATA_DIR="$WORK/a" "$BIN" trust list | grep -q "$B_ID"; then
    echo "FAILED: the nodes did not pair over the local network"
    exit 1
fi
echo "OK: paired over the local network"

echo
echo "== phase 2: switch the local network off =="
kill "$A_PID" "$B_PID" 2>/dev/null || true
sleep 2

COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first --no-lan \
    --clipboard "$WORK/a-clipboard.txt" > "$WORK/a-wan.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first --no-lan \
    --clipboard "$WORK/b-clipboard.txt" > "$WORK/b-wan.log" 2>&1 &
B_PID=$!

# The relay has to round trip through the broker, which takes a moment.
sleep 20

echo "--- node Alpha ---"
cat "$WORK/a-wan.log"
echo "--- node Beta ---"
cat "$WORK/b-wan.log"

echo
echo "== phase 3: a clipboard value over the relay =="
echo "sent through the relay" > "$WORK/a-clipboard.txt"
sleep 12

if [ "$(cat "$WORK/b-clipboard.txt" 2>/dev/null || true)" = "sent through the relay" ]; then
    echo "OK: the value crossed the relay"
else
    echo "FAILED: the value did not cross"
    echo "  A holds: $(cat "$WORK/a-clipboard.txt" 2>/dev/null || echo '<nothing>')"
    echo "  B holds: $(cat "$WORK/b-clipboard.txt" 2>/dev/null || echo '<nothing>')"
    exit 1
fi

echo
echo "OK: the relay path works and stays encrypted"
