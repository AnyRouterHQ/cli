#!/usr/bin/env bash
# prove-launch.sh <run-dir>: features home-card + launch-agent end to end.
# Exit 0 only if every assertion holds. Evidence lands in <run>/evidence/.
set -uo pipefail
run="${1:?usage: prove-launch.sh <run-dir>}"
tx="$(dirname "$0")/tx.sh"; ev="$run/evidence"; . "$run/env.sh"
fail=0; ok() { echo "ok   $1"; }; no() { echo "FAIL $1"; fail=1; }
has() { grep -qF -- "$2" "$1" && ok "$3" || no "$3"; }
"$tx" "$run" start || exit 1
"$tx" "$run" wait '$133.83' 15 || { no "home card never showed the account balance"; "$tx" "$run" shot home-timeout >/dev/null; exit 1; }
"$tx" "$run" shot home >/dev/null
has "$ev/home.txt" "0.1." "home shows the build version"
has "$ev/home.txt" "verify@example.com" "home shows the account from the gateway"
has "$ev/home.txt" "❯ claude" "home selects claude (stub on PATH)"
has "$ev/home.txt" "↵ launch" "footer offers launch"
grep -q "sk-ar-v1-verifyverifyverifyverify0000" "$ev/home.txt" && no "full key leaked on the home card" || ok "no full key on the home card"
"$tx" "$run" keys Enter
for _ in $(seq 40); do [ -s "$ev/exit-code.txt" ] && break; sleep 0.25; done
has "$ev/exit-code.txt" "EXIT=0" "anyr exits 0 after the agent exits 0"
has "$ev/agent-claude.txt" "base=http://127.0.0.1:$MOCK_PORT" "agent got the gateway base URL"
has "$ev/agent-claude.txt" "tokenset=yes" "agent got a credential"
has "$ev/agent-claude.txt" "model=anyrouter/auto" "agent got the default model"
grep -q "sk-ar-v1-verifyverifyverifyverify0000" "$ev/agent-claude.txt" && no "agent argv/env record shows the full key" || ok "record holds no full key"
for p in /v1/me /v1/credits /v1/key; do grep -qF "GET $p" "$run/mock.log" && ok "gateway saw GET $p" || no "gateway never saw GET $p"; done
exit $fail
