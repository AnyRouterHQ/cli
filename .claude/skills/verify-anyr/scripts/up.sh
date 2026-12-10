#!/usr/bin/env bash
# up.sh <run-id>: build once, then make an isolated run dir with a temp HOME,
# a fake-key config pointing at the local mock gateway, and a stub `claude`.
# Prints the run dir. Env for later steps is in <run>/env.sh.
set -euo pipefail
id="${1:?usage: up.sh <run-id>}"
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../../.." && pwd)"
out="${VERIFY_OUT:-${XDG_STATE_HOME:-$HOME/.local/state}/verify-anyr}"
run="$out/$id"
[ ! -e "$run" ] || { echo "up: $run exists; pick a new run id" >&2; exit 1; }
mkdir -p "$run/home/.anyrouter" "$run/bin" "$run/evidence"
tdir="${VERIFY_TARGET_DIR:-$out/target}"
[ -x "$tdir/debug/anyr" ] || (cd "$repo" && nice -n 10 env CARGO_TARGET_DIR="$tdir" cargo build --locked -j2 >&2)
python3 "$here/mock_gateway.py" "$run/port" >/dev/null 2>"$run/mock.log" </dev/null &
echo $! > "$run/mock.pid"
for _ in $(seq 50); do [ -s "$run/port" ] && break; sleep 0.1; done
[ -s "$run/port" ] || { echo "up: mock did not start" >&2; kill "$(cat "$run/mock.pid")"; exit 1; }
port="$(cat "$run/port")"
# FAKE key only: never a real user key. The mock answers every route the home card reads.
cat > "$run/home/.anyrouter/config.yaml" <<EOF
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-verifyverifyverifyverify0000
    base_url: http://127.0.0.1:$port
EOF
# Stub agent: records what anyr handed it, then exits. Nothing leaves the machine.
cat > "$run/bin/claude" <<EOF
#!/bin/sh
{ echo "argv=\$*"; echo "base=\$ANTHROPIC_BASE_URL"; echo "model=\$ANTHROPIC_MODEL"; echo "tokenset=\$([ -n "\$ANTHROPIC_AUTH_TOKEN\$ANTHROPIC_API_KEY" ] && echo yes || echo no)"; } > "$run/evidence/agent-claude.txt"
exit 0
EOF
chmod +x "$run/bin/claude"
cat > "$run/env.sh" <<EOF
export RUN="$run" ANYR_BIN="$tdir/debug/anyr" MOCK_PORT=$port
export HOME="$run/home" ANYROUTER_HOME="$run/home/.anyrouter"
export PATH="$run/bin:/usr/bin:/bin"
export ANYR_NO_UPDATE=1 ANYR_NO_CATALOG=1 ANYR_TELEMETRY=0 DO_NOT_TRACK=1 NO_COLOR=1
unset ANYROUTER_API_KEY ANYROUTER_MANAGEMENT_KEY ANYROUTER_PROFILE ANYR_OUTPUT ANYR_AGENTS
EOF
echo "$run"
