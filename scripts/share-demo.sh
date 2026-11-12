#!/bin/sh
# End to end check of Milestone M3 (Share plugin):
# Two nodes pair over the local network and stream a file chunked with
# sliding-window ACKs and SHA-256 verification.
#
# Usage: scripts/share-demo.sh

set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'kill "${A_PID:-0}" "${B_PID:-0}" 2>/dev/null || true; rm -rf "$WORK"' EXIT

echo "== building =="
cargo build --quiet --release -p cosync-daemon

BIN="$ROOT/target/release/cosync"

mkdir -p "$WORK/a-downloads" "$WORK/b-downloads"

echo "== starting two nodes =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first \
    --download-dir "$WORK/a-downloads" > "$WORK/a.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first \
    --download-dir "$WORK/b-downloads" > "$WORK/b.log" 2>&1 &
B_PID=$!

sleep 8

A_ID=$(sed -n 's/^cosync node //p' "$WORK/a.log")
B_ID=$(sed -n 's/^cosync node //p' "$WORK/b.log")

echo "Alpha device ID: $A_ID"
echo "Beta device ID:  $B_ID"

if ! grep -q "paired with $B_ID" "$WORK/a.log" && ! grep -q "connected: Beta" "$WORK/a.log"; then
    echo "FAILED: nodes did not pair"
    cat "$WORK/a.log"
    cat "$WORK/b.log"
    exit 1
fi
echo "OK: the two nodes paired"

echo
echo "== test 1: sending a file from Alpha to Beta =="
# Create a 256 KB test file
SOURCE_FILE="$WORK/sample_report.pdf"
head -c 262144 /dev/urandom > "$SOURCE_FILE"
ORIGINAL_HASH=$(shasum -a 256 "$SOURCE_FILE" | cut -d ' ' -f 1)
echo "Original SHA-256: $ORIGINAL_HASH"

COSYNC_DATA_DIR="$WORK/a" "$BIN" send "$B_ID" "$SOURCE_FILE"

sleep 3

RECEIVED_FILE="$WORK/b-downloads/sample_report.pdf"
if [ ! -f "$RECEIVED_FILE" ]; then
    echo "FAILED: Beta did not receive the file"
    echo "--- Alpha log ---"
    cat "$WORK/a.log"
    echo "--- Beta log ---"
    cat "$WORK/b.log"
    exit 1
fi

RECEIVED_HASH=$(shasum -a 256 "$RECEIVED_FILE" | cut -d ' ' -f 1)
echo "Received SHA-256: $RECEIVED_HASH"

if [ "$ORIGINAL_HASH" != "$RECEIVED_HASH" ]; then
    echo "FAILED: SHA-256 mismatch!"
    exit 1
fi
echo "OK: file received and SHA-256 checksum verified!"

echo
echo "== test 2: filename collision handling =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" send "$B_ID" "$SOURCE_FILE"
sleep 3

COLLISION_FILE="$WORK/b-downloads/sample_report (1).pdf"
if [ ! -f "$COLLISION_FILE" ]; then
    echo "FAILED: Duplicate filename was not disambiguated to (1)"
    ls -la "$WORK/b-downloads"
    exit 1
fi

COLLISION_HASH=$(shasum -a 256 "$COLLISION_FILE" | cut -d ' ' -f 1)
if [ "$ORIGINAL_HASH" != "$COLLISION_HASH" ]; then
    echo "FAILED: Collided file SHA-256 mismatch!"
    exit 1
fi
echo "OK: collision avoided, saved as 'sample_report (1).pdf' with matching hash!"

echo
echo "== all M3 share tests passed =="
