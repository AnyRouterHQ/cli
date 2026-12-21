#!/usr/bin/env bash
# Run N benchmark rounds back to back, appending each to the history.
#
#   ./rattle/bench-loop.sh [rounds] [runs per round]
#
# Use this when no other build or benchmark is running: two at once skew each
# other's timings.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
rounds=${1:-10}
runs=${2:-100}

for i in $(seq "$rounds"); do
  echo "== round $i of $rounds"
  "$here/bench.sh" "$runs"
done
echo "== done: $rounds rounds"
