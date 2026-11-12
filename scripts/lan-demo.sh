#!/bin/sh
# End to end check of the LAN transport and the clipboard plugin: two nodes on
# one machine must find each other, pair, and pass a clipboard value across.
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
COSYNC_DATA_DIR="$WORK/a" "$BIN" run --name Alpha --accept-first \
    --clipboard "$WORK/a-clipboard.txt" > "$WORK/a.log" 2>&1 &
A_PID=$!
COSYNC_DATA_DIR="$WORK/b" "$BIN" run --name Beta --accept-first \
    --clipboard "$WORK/b-clipboard.txt" > "$WORK/b.log" 2>&1 &
B_PID=$!

sleep 8

A_ID=$(sed -n 's/^cosync node //p' "$WORK/a.log")
B_ID=$(sed -n 's/^cosync node //p' "$WORK/b.log")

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

FAILED=0

# 1. The two nodes found each other and paired.
if grep -q "paired with $B_ID" "$WORK/a.log" &&
   grep -q "paired with $A_ID" "$WORK/b.log" &&
   COSYNC_DATA_DIR="$WORK/a" "$BIN" trust list | grep -q "$B_ID" &&
   COSYNC_DATA_DIR="$WORK/b" "$BIN" trust list | grep -q "$A_ID"; then
    echo "OK: the two nodes discovered and paired with each other"
else
    echo "FAILED: the nodes did not pair"
    FAILED=1
fi

# 2. A clipboard value crossed from A to B.
echo "hello from Alpha" > "$WORK/a-clipboard.txt"
sleep 3

if [ "$(cat "$WORK/b-clipboard.txt" 2>/dev/null || true)" = "hello from Alpha" ]; then
    echo "OK: the clipboard value reached the other device"
else
    echo "FAILED: the clipboard value did not cross"
    echo "  A holds: $(cat "$WORK/a-clipboard.txt" 2>/dev/null || echo '<nothing>')"
    echo "  B holds: $(cat "$WORK/b-clipboard.txt" 2>/dev/null || echo '<nothing>')"
    FAILED=1
fi

# 3. And back the other way.
echo "hello from Beta" > "$WORK/b-clipboard.txt"
sleep 3

if [ "$(cat "$WORK/a-clipboard.txt" 2>/dev/null || true)" = "hello from Beta" ]; then
    echo "OK: the clipboard value crossed back"
else
    echo "FAILED: the clipboard value did not cross back"
    FAILED=1
fi

exit $FAILED
