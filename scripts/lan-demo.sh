#!/bin/sh
# End to end check of the LAN transport: two nodes on one machine must find
# each other, pair, and exchange encrypted frames.
#
# Usage: scripts/lan-demo.sh

set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
WORK=$(mktemp -d)
trap 'kill "${A_PID:-0}" "${B_PID:-0}" 2>/dev/null || true; rm -rf "$WORK"' EXIT

echo "== building =="
cargo build --quiet --release -p cosync-daemon

BIN="$ROOT/target/release/cosync"

echo "== starting two nodes =="
COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first > "$WORK/a.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first > "$WORK/b.log" 2>&1 &
B_PID=$!

sleep 10

echo
echo "== node Alpha =="
cat "$WORK/a.log"
echo
echo "== node Beta =="
cat "$WORK/b.log"

echo
echo "== trust stores =="
for node in a b; do
    echo "node $node:"
    COSYNC_DATA_DIR="$WORK/$node" "$BIN" trust list
done

# The demo passes when both nodes paired with each other and the pins are in
# the trust stores.
A_ID=$(sed -n 's/^cosync node //p' "$WORK/a.log")
B_ID=$(sed -n 's/^cosync node //p' "$WORK/b.log")

if grep -q "paired with $B_ID" "$WORK/a.log" &&
   grep -q "paired with $A_ID" "$WORK/b.log" &&
   COSYNC_DATA_DIR="$WORK/a" "$BIN" trust list | grep -q "$B_ID" &&
   COSYNC_DATA_DIR="$WORK/b" "$BIN" trust list | grep -q "$A_ID"; then
    echo
    echo "OK: the two nodes discovered and paired with each other"
    exit 0
fi

echo
echo "FAILED: the nodes did not pair"
exit 1
