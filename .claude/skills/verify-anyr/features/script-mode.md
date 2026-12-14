# Script mode: exit codes and --json

Without a TTY anyr never prompts. Failures map to exit codes 0-8 and, with `--json`, one JSON error object.

## Sub-features

- `exit-codes` 401 to 4, 402 to 8, 429 to 5, 404 to 3, network to 7.
- `json-envelope` an error is one `{"error":{"code","exit","message","hint","retryable","request_id"}}` object.
- `no-prompt` a command that would ask exits 6 with the `--yes` rerun as the hint.

## How to get to it (user POV)

- `anyr usage --json`, `anyr whoami --json`, any command with stdout piped.

## Driving it with tx.sh

Preconditions: baseline. This feature needs no tmux; the repo already owns the check.

- **Whole matrix.** From the CLI repo root: `scripts/smoke.sh <run>/../target/debug/anyr --mock` (it brings its own mock, `scripts/smoke_mock.py`, and fresh HOME). Every line must start `ok`.
- **One probe against this run.** `. <run>/env.sh; "$ANYR_BIN" whoami --json </dev/null; echo $?`. Expect `0` and JSON with the account.
- **Mapped error.** `ANYROUTER_API_KEY=sk-ar-v1-verifyverifyverifyverify0000 "$ANYR_BIN" usage --json` against `/v1/status/402` is not wired (base_url is fixed in config): point `base_url` at `http://127.0.0.1:$MOCK_PORT/v1/status/402` and expect exit 8.

## Gotchas

- Delegated and not run in the proof run. Treat as unproven until a run records the exit codes.
- Exit codes changed in the design A release; `scripts/smoke.sh` is the source of truth.
