#!/bin/sh
# Sends a file between two devices that share no network: the two pair over
# the relay with a code, then run with the local network switched off and the
# file goes through the broker.
#
# Usage: scripts/relay-file-demo.sh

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

cargo build --quiet --manifest-path "$ROOT/Cargo.toml" -p cosync-daemon

if pgrep -f "CoSync.app/Contents/MacOS/cosync-macos" >/dev/null 2>&1; then
    echo "FAILED: quit the CoSync menu bar app first"
    exit 1
fi

echo "== pair the two over the relay =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" pair --yes --timeout 120 --name Alpha > "$WORK/pair-a.log" 2>&1 &
PAIR_PID=$!

CODE=""
for _ in $(seq 1 30); do
    CODE=$(sed -n 's/^Pairing code: //p' "$WORK/pair-a.log" | head -n 1)
    [ -n "$CODE" ] && break
    sleep 1
done
[ -n "$CODE" ] || { echo "FAILED: no code"; cat "$WORK/pair-a.log"; exit 1; }

COSYNC_DATA_DIR="$WORK/b" "$BIN" pair "$CODE" --yes --timeout 120 --name Beta > "$WORK/pair-b.log" 2>&1
wait "$PAIR_PID" || true
echo "OK: paired"

A_ID=$(COSYNC_DATA_DIR="$WORK/a" "$BIN" id)
B_ID=$(COSYNC_DATA_DIR="$WORK/b" "$BIN" id)

echo
echo "== run both with the local network off =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first --no-lan \
    --download-dir "$WORK/a-downloads" > "$WORK/a.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first --no-lan \
    --download-dir "$WORK/b-downloads" > "$WORK/b.log" 2>&1 &
B_PID=$!

sleep 15

echo "== send a file from Alpha to Beta =="
# Larger than the 10 KB MQTT default limit, so a real file is exercised.
yes "a line of a file that goes over the relay" | head -c 200000 > "$WORK/payload.txt"

COSYNC_DATA_DIR="$WORK/a" "$BIN" send "$B_ID" "$WORK/payload.txt"

for _ in $(seq 1 20); do
    [ -f "$WORK/b-downloads/payload.txt" ] && break
    sleep 1
done

if [ ! -f "$WORK/b-downloads/payload.txt" ]; then
    echo "FAILED: the file did not arrive over the relay"
    echo "--- b.log ---"
    tail -20 "$WORK/b.log"
    exit 1
fi

if cmp -s "$WORK/payload.txt" "$WORK/b-downloads/payload.txt"; then
    echo "OK: the file crossed the relay with identical contents"
else
    echo "FAILED: the received file differs"
    exit 1
fi
