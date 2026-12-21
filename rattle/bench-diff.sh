#!/usr/bin/env bash
# Summarize the benchmark history: for each label, every round's median, the
# average, and the latest round's delta from that average.
#
#   ./rattle/bench-diff.sh [history file]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
file=${1:-$here/bench-history.md}
[ -e "$file" ] || { echo "no history at $file" >&2; exit 1; }

printf '%-18s %4s %7s %5s %5s %5s %9s\n' "label" "n" "avg" "min" "max" "last" "last-avg"
awk -F'|' '
  /^\| [0-9]{4}-/ {
    label = $3; med = $5
    gsub(/^ +| +$/, "", label)
    gsub(/^ +| +$/, "", med)
    n[label]++
    sum[label] += med
    if (!(label in mn) || med + 0 < mn[label]) mn[label] = med + 0
    if (!(label in mx) || med + 0 > mx[label]) mx[label] = med + 0
    last[label] = med + 0
  }
  END {
    for (l in last) {
      if (n[l] < 5) continue
      avg = sum[l] / n[l]
      delta = (avg + 0 == 0 ? 0 : (last[l] - avg) * 100 / avg)
      printf "%-18s %4d %7.1f %5d %5d %5d %+8.1f%%\n", l, n[l], avg, mn[l], mx[l], last[l], delta
    }
  }' "$file" | sort

echo
echo "machine   $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ //')"
echo "cores     $(nproc) threads"
echo "memory    $(awk '/MemTotal/{printf "%.0f GB", $2/1048576}' /proc/meminfo)"
echo "rustc     $(rustc --version 2>/dev/null | cut -d' ' -f1-2)"
echo "rattle    locally bootstrapped stage 2 compiler, whole-program O3"
echo "workload  civil + sort ports; both sides print the same checksum"
echo "rounds    $(grep -c '^| 20' "$file") recorded, latest $(grep '^| 20' "$file" | tail -1 | cut -d'|' -f2 | sed 's/^ //;s/ $//')"
