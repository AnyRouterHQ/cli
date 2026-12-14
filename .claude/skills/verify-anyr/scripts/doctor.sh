#!/usr/bin/env bash
# doctor.sh <run-dir>: read-only. Exit 0 only if this run is worth driving.
set -uo pipefail
run="${1:?usage: doctor.sh <run-dir>}"
. "$run/env.sh"
bad=0; chk() { if eval "$2" >/dev/null 2>&1; then echo "ok   $1"; else echo "FAIL $1"; bad=1; fi; }
chk "binary built" '[ -x "$ANYR_BIN" ]'
chk "version is $(grep -m1 '^version' "$(dirname "$0")/../../../../Cargo.toml" | cut -d'"' -f2)" '"$ANYR_BIN" --version | grep -q "$(grep -m1 "^version" "$(dirname "$0")/../../../../Cargo.toml" | cut -d\" -f2)"'
chk "mock pid is ours and alive" 'kill -0 "$(cat "$run/mock.pid")"'
chk "mock owns port $MOCK_PORT" 'curl -sf "http://127.0.0.1:$MOCK_PORT/v1/me" | grep -q balance'
chk "config uses the mock, not prod" 'grep -q "base_url: http://127.0.0.1:$MOCK_PORT" "$run/home/.anyrouter/config.yaml"'
chk "config key is the fake key" 'grep -q "api_key: sk-ar-v1-verifyverify" "$run/home/.anyrouter/config.yaml"'
chk "tmux present" 'command -v tmux'
chk "stub claude first on PATH" '[ "$(command -v claude)" = "$run/bin/claude" ]'
exit $bad
