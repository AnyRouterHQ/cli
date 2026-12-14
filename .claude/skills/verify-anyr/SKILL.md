---
name: verify-anyr
description: Verify the anyr CLI (Rust, AnyRouterHQ/cli) the way a user runs it, by driving the packaged binary's launcher home card and agent launch inside an isolated tmux pane with a temp HOME, a fake key, a local mock gateway and a stub agent. Use after any change to src/launcher, src/tui, src/cmd/launch*, config handling, login or exit codes, and before cutting a release.
---

# verify-anyr

Drives the real `anyr` binary in a real terminal and saves the screen, exit code and what the agent received. It never touches a real key, the user's `~/.anyrouter`, or the network.

## Why this target (evidence, last 30 days)

- 2,536 Claude Code transcripts were scanned. The anyr CLI launcher and home card had the most fixes and no scripted check that anyone could run on a built binary.
- `git log origin/main --since=30.days` on the CLI repo: 114 commits, about 15 of them `fix(launcher)` or `fix(tui)` (terminal not restored on signal, keys lost to a report, wrong account shown after login, one lookup deadline, 503 retries, picker sizing, proxies, installer cwd). Each was found by review or by the owner after merge, not by a repeatable run.
- Other lines of fixes: exit-6 hint not runnable, update swap, `--json` envelope, `keys` needing a management key. These are covered by `scripts/smoke.sh --mock` and `tests/json_contract.rs`; this skill does not repeat them.
- Existing coverage and the gap: Rust tests (`tests/launcher_process.rs`, `tests/common/pty.rs`) drive the launcher in a Rust-owned PTY, and `scripts/smoke.sh` covers non-TTY flags. Nothing gives an agent the "look at the screen, press keys, check what the agent child received" loop on the built binary. Web, model and deploy surfaces already have verify-anyrouter, verify-model and verify-deploy-lease in the anyrouter repo; the iOS app has verify-anyrouter-ios.

## Launch

Run from this skill's `scripts/` dir. One run = one id; ids are never reused.

```
RUN=$(scripts/up.sh my-run-1)      # builds target/debug/anyr once (nice, -j2), prints the run dir
```

`up.sh` creates `<out>/<id>/{home,bin,evidence}`, starts `scripts/mock_gateway.py` on a random loopback port, writes a config with a fake key (`sk-ar-v1-verifyverify…`) and that port, and puts a stub `claude` on PATH. `<out>` is `$VERIFY_OUT`, else `~/.local/state/verify-anyr`. Set `VERIFY_TARGET_DIR` to reuse a cargo target dir. Ready means `doctor.sh` passes. The build needs MemAvailable >= 6 GB and one cargo at a time.

## Doctor

```
scripts/doctor.sh "$RUN"           # read-only; exit 0 = worth driving
```

Checks: binary built and its version equals Cargo.toml, mock pid alive and answering on our port, config points at the mock and holds the fake key, tmux exists, the stub `claude` is first on PATH. Run it first whenever anything looks off.

## Drive

Everything goes through `scripts/tx.sh <run> <cmd>` (a private tmux server named `verify-<id>`, 110x34):

| cmd | does |
| --- | --- |
| `start [args]` | launch `anyr [args]`; its exit code lands in `evidence/exit-code.txt` |
| `keys Enter` / `keys m` / `keys q` | send keys (tmux names) |
| `wait '<text>' [secs]` | block until the screen shows text, else print the last screen and fail |
| `shot <name>` | save the screen to `evidence/<name>.txt` and print it |
| `alive` / `stop` | is the pane running / kill this run's tmux server only |

Stable handles are screen strings, not coordinates: the footer line (`↵ launch   m model   c configure …`), the selected row (`❯ claude`), `account`, `credits`. Features and their exact steps are in [features/README.md](features/README.md).

One-shot proof of the two main features: `scripts/prove-launch.sh "$RUN"` (13 assertions, exit 0 = pass).

## Evidence

Proof standard: exercise the user path (press the keys a user presses), capture the screen before and after, the child's exit code, and what the agent child received (`evidence/agent-claude.txt`), plus the gateway request log (`evidence/mock-requests.log`). Mocks: only the gateway (a production boundary: the CLI talks to it over HTTP) and the agent binary (a stub that records argv and env, then exits 0). Real agents, real keys and the live gateway are out of scope; for those use `cargo test --test e2e_live` with the test key mechanism in the repo's AGENTS.md.

Always assert the key never appears in full on screen or in the agent record. Report an unreachable path with the command tried; do not call a skipped path verified.

## Cleanup

```
scripts/down.sh "$RUN"             # kills this run's tmux server and mock pid (never by name), removes home and bin
```

Run it after every failed attempt too. It keeps `<run>/evidence/` and `env.sh`; delete a run dir by hand only when its evidence is no longer needed.

## Helpers

| script | use |
| --- | --- |
| `scripts/up.sh <id>` | build and create an isolated run, print its dir |
| `scripts/doctor.sh <run>` | read-only readiness check |
| `scripts/tx.sh <run> <cmd>` | tmux driver, table above |
| `scripts/prove-launch.sh <run>` | home-card and launch-agent proof |
| `scripts/down.sh <run>` | stop what the run started, keep evidence |
| `scripts/mock_gateway.py <port-file>` | stdlib fake gateway (`/v1` and `/api/v1`); `/v1/status/<n>` answers HTTP n |

## Not covered

macOS builds, the Apple local model, Windows, real agents (claude, codex, opencode), real login in a browser, auto-update. See each feature's Gotchas.
