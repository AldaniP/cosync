#!/bin/sh
# Proves what the app promises once a device is known:
#
#   1. a received file lands in ~/Downloads/cosystem
#   2. a device that was forgotten has to be paired again
#
# The macOS menu bar app has to be closed while this runs, otherwise it joins
# the same network session and takes part in the exchange.
#
# Usage: scripts/management-demo.sh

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
DOWNLOAD_DIR="$HOME/Downloads/cosystem"

cargo build --quiet --manifest-path "$ROOT/Cargo.toml" -p cosync-daemon

if pgrep -f "CoSync.app/Contents/MacOS/cosync-macos" >/dev/null 2>&1; then
    echo "FAILED: quit the CoSync menu bar app first"
    exit 1
fi

start_nodes() {
    # $1 = extra flags for the second node
    COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first > "$WORK/a.log" 2>&1 &
    A_PID=$!
    COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta $1 > "$WORK/b.log" 2>&1 &
    B_PID=$!
}

device_id() {
    COSYNC_DATA_DIR="$WORK/$1" "$BIN" id
}

echo "== phase 1: pair the two daemons =="
start_nodes "--accept-first"
sleep 8

A_ID=$(device_id a)
B_ID=$(device_id b)

if ! COSYNC_DATA_DIR="$WORK/a" "$BIN" trust list | grep -q "$B_ID"; then
    echo "FAILED: they did not pair"
    tail -5 "$WORK/a.log" "$WORK/b.log"
    exit 1
fi
echo "OK: paired ($A_ID <-> $B_ID)"

echo
echo "== phase 2: a file arrives in $DOWNLOAD_DIR =="
NAME="cosync-demo-$$.txt"
printf 'hello from Alpha %s\n' "$(date)" > "$WORK/$NAME"

COSYNC_DATA_DIR="$WORK/a" "$BIN" send "$B_ID" "$WORK/$NAME"

for _ in $(seq 1 20); do
    [ -f "$DOWNLOAD_DIR/$NAME" ] && break
    sleep 0.5
done

if [ ! -f "$DOWNLOAD_DIR/$NAME" ]; then
    echo "FAILED: the file did not arrive in $DOWNLOAD_DIR"
    ls -la "$DOWNLOAD_DIR" 2>/dev/null || echo "  (the folder does not exist)"
    exit 1
fi

if cmp -s "$WORK/$NAME" "$DOWNLOAD_DIR/$NAME"; then
    echo "OK: $DOWNLOAD_DIR/$NAME arrived with identical contents"
else
    echo "FAILED: the received file differs"
    exit 1
fi

rm -f "$DOWNLOAD_DIR/$NAME"

echo
echo "== phase 3: a forgotten device has to pair again =="
kill "$A_PID" "$B_PID" 2>/dev/null || true
wait "$A_PID" "$B_PID" 2>/dev/null || true
A_PID=""
B_PID=""

# Forget Alpha on Beta's side.
COSYNC_DATA_DIR="$WORK/b" "$BIN" trust remove "$A_ID"

if COSYNC_DATA_DIR="$WORK/b" "$BIN" trust list | grep -q "$A_ID"; then
    echo "FAILED: the device is still trusted"
    exit 1
fi
echo "OK: $A_ID is no longer trusted by Beta"

# Restart both. Beta no longer trusts Alpha, so it must ask for a pairing
# instead of accepting the connection. Beta runs without --accept-first, so
# the request is only printed.
start_nodes ""
sleep 12

if grep -q "a device wants to pair" "$WORK/b.log"; then
    echo "OK: Beta asks to pair again:"
    grep -A 1 "a device wants to pair" "$WORK/b.log" | head -2
else
    echo "FAILED: Beta accepted the device without asking"
    tail -8 "$WORK/b.log"
    exit 1
fi

echo
echo "== all management checks passed =="
