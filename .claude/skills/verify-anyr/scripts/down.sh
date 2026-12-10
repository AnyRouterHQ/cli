#!/usr/bin/env bash
# down.sh <run-dir>: stop what up.sh and tx.sh started (by pid/socket, never by name).
# Removes the temp HOME and stub; keeps <run>/evidence and the mock log.
set -uo pipefail
run="${1:?usage: down.sh <run-dir>}"
"$(dirname "$0")/tx.sh" "$run" stop 2>/dev/null
[ -f "$run/mock.pid" ] && kill "$(cat "$run/mock.pid")" 2>/dev/null
cp "$run/mock.log" "$run/evidence/mock-requests.log" 2>/dev/null
rm -rf "$run/home" "$run/bin" "$run/mock.pid" "$run/port"
echo "evidence kept: $run/evidence"
