# Launch an agent

Pressing Enter on the selected agent row writes the agent's config and env, runs the agent, and exits with the agent's code.

## Sub-features

- `launch-handoff` the agent child sees the gateway base URL, a credential and the model.
- `launch-exit` anyr exits with the agent's exit code.
- `launch-direct` `anyr claude [--model <id>]` skips the home card and does the same.
- `launch-model` `m` on the home card opens the model picker; a pick changes the model the agent receives.

## How to get to it (user POV)

- Home card, selected row, `↵`.
- Terminal: `anyr claude` (also opencode, pi, fx, grok, pool).

## Driving it with tx.sh

Preconditions: baseline; the stub records to `<run>/evidence/agent-claude.txt`.

- **Enter.** `TX <run> start`, `TX <run> wait '$133.83'`, `TX <run> keys Enter`. Within 10 s `evidence/exit-code.txt` holds `EXIT=0`.
- **Handoff proof.** `evidence/agent-claude.txt` has `base=http://127.0.0.1:<MOCK_PORT>`, `model=anyrouter/auto`, `tokenset=yes`; `mock-requests.log` shows `GET /v1/me`, `/v1/credits`, `/v1/key`.
- **Direct.** `TX <run> start claude --model anyrouter/free`; same files; `model=` reflects the flag.
- **Key hygiene.** `grep -r sk-ar-v1-verifyverifyverifyverify0000 <run>/evidence` returns nothing.
- Whole journey: `scripts/prove-launch.sh <run>`.

## Gotchas

- Only the Enter path is proven. `launch-direct` and `launch-model` are unproven; run them and fix this file.
- The stub exits 0, so a non-zero agent exit is not exercised: edit `<run>/bin/claude` to `exit 3` and expect `EXIT=3`.
- Real agents read their own config dirs; the stub does not, so config-file writes for opencode/pi/fx are unverified here.
- `ANYR_AGENTS` overrides PATH probing and `env.sh` unsets it on purpose.
