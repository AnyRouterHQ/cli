#!/usr/bin/env bash
# Summarize the benchmark history: for each label, the last two medians and
# the change between them, as a plain regression report.
#
#   ./rattle/bench-diff.sh [history file]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
file=${1:-$here/bench-history.md}
[ -e "$file" ] || { echo "no history at $file" >&2; exit 1; }

awk -F'|' '
  /^\| [0-9]{4}-/ {
    label = $3; med = $5
    gsub(/^ +| +$/, "", label)
    gsub(/^ +| +$/, "", med)
    prev[label] = last[label]
    last[label] = med
  }
  END {
    printf "%-18s %9s %9s %8s\n", "label", "previous", "latest", "change"
    for (l in last) {
      if (prev[l] == "")
        printf "%-18s %9s %9s %8s\n", l, "-", last[l], "-"
      else if (prev[l] + 0 == 0)
        printf "%-18s %9s %9s %8s\n", l, prev[l], last[l], "-"
      else
        printf "%-18s %9s %9s %+7.1f%%\n", l, prev[l], last[l], (last[l] - prev[l]) * 100 / prev[l]
    }
  }' "$file" | sort
