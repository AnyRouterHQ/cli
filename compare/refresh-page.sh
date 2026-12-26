#!/usr/bin/env bash
# Publish the newest CI comparison to the public report page, if there is one.
# Run from cron; it uses origin/main, not the files in the checkout.
set -euo pipefail

id=53iQTTOZkTwgMTPD
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
state="${XDG_STATE_HOME:-$HOME/.local/state}/anyr-langs-page"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

git -C "$repo" fetch -q origin \
  +refs/heads/main:refs/remotes/origin/main +refs/heads/langs-data:refs/remotes/origin/langs-data
# A new run or a new page design both count as a change.
now="$(git -C "$repo" rev-parse origin/langs-data origin/main:compare/page origin/main:compare/run.py)"
if [ "$now" = "$(cat "$state" 2>/dev/null || true)" ]; then exit 0; fi

git -C "$repo" archive origin/main compare | tar -x -C "$work"
git -C "$repo" show origin/langs-data:history.jsonl > "$work/history.jsonl"
tail -n 1 "$work/history.jsonl" > "$work/record.json"
# A run that lost its tests or its bench cannot fill the page: keep the last good one.
jq -e '.langs.rust.test and .langs.blood.test and (.bench.commands | length > 0)' \
  "$work/record.json" > /dev/null || { echo "$(date -Is) last run is incomplete, page kept"; exit 0; }

python3 "$work/compare/run.py" page --record "$work/record.json" \
  --history "$work/history.jsonl" --out "$work/report.html"
sed -i 's/name="claude:search"/name="description"/' "$work/report.html"
label="$(jq -r '(.commit[:7]) + " " + (.date[:10])' "$work/record.json")"
ANYR_NO_UPDATE=1 anyr artifact publish "$work/report.html" --id "$id" --label "$label" --yes --json > /dev/null
mkdir -p "$(dirname "$state")"
printf '%s\n' "$now" > "$state"
echo "$(date -Is) published $label"
