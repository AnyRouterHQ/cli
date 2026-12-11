# anyr sandbox

A coding agent whose workspace and model both live in one cloud sandbox. Code and prompts stay on the user's sandbox: no AnyRouter, Anthropic or OpenAI hop.

```
anyr sandbox up --gpu L4 --model Qwen/Qwen2.5-Coder-7B-Instruct [--agent claude|opencode]
anyr sandbox attach <id> | pull <id> [--apply] | down <id> | ls
```

Flags for `up`: `--provider` (default modal), `--gpu`, `--model <hf id>`, `--agent`, `--max-hours` (default 4, max 24), `--idle-stop` (default 20m), `--region`, `--open-egress`, `--include-env`, `--dry-run`, `--yes`.

## Flow

1. Print the GPU price per hour and the hard stop; ask (or need `--yes`) when the worst case is above $5 or the price is unknown.
2. Warm-up sandbox, network open, no GPU, no code: downloads the weights to the `anyr-models` volume, then is destroyed. Only `HF_TOKEN` enters it.
3. Run sandbox, GPU, **network blocked at creation**, volume mounted. The repo goes up as a tar of git's files (tracked and untracked, not ignored, no `.env*`) and is committed as a base inside the sandbox.
4. vLLM starts on 127.0.0.1 with a per-launch random bearer token, offline (`HF_HUB_OFFLINE=1`). It serves `/v1/messages` (Claude Code) and `/v1/chat/completions` (OpenCode). `/v1/responses` is not served, so Codex is not supported.
5. Self-test inside the sandbox: the local model must answer and every probed host (api.anthropic.com, api.openai.com, anyrouter.dev, huggingface.co, registry.npmjs.org, models.dev, github.com) must be unreachable. Anything else, including a missing probe or no curl, destroys the sandbox and fails the launch.
6. The agent runs in a PTY attached to the local terminal, in `/work`.
7. `pull` writes `git diff --binary` against the base to `.git/anyr/<id>.patch` and prints a diffstat. The working tree changes only with `--apply` (`git apply --check` first). `down` pulls first and refuses to destroy if the pull fails (`--no-pull` discards).

Why two sandboxes: Modal's `block_network` cannot be lifted, so the weights are cached before the run sandbox exists.

## Privacy model

- Enforcement is the blocked network plus the self-test. Agent flags are the second line.
- Claude Code: `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, `DISABLE_TELEMETRY`, `DISABLE_ERROR_REPORTING`, `DISABLE_AUTOUPDATER`, `CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY`, `CLAUDE_CODE_DISABLE_FEATURE_FLAGS`, `DO_NOT_TRACK`; WebFetch and WebSearch denied; every model alias pinned to the local model; `ANTHROPIC_AUTH_TOKEN` only. OpenCode: autoupdate off, share disabled, one `local` provider for `model` and `small_model`. No other agent is allowed until its flags are verified.
- anyr's own telemetry, relay, MCP wiring and `X-AnyRouter-*` headers are not used in this mode.
- Provider token: `MODAL_TOKEN_ID` and `MODAL_TOKEN_SECRET` from the environment, handed to the helper process environment only; not on argv, not written by anyr.
- Not zero-trust: weights and prompts are decrypted in GPU memory on the provider. Modal documents encryption at rest, region pinning, and log retention of 1 day (Starter) or 30 days (Team); stdout of a container becomes logs, and the agent runs in an exec PTY, not app output.
- `--open-egress` turns privacy mode off, keeps the network, skips the self-test, and prints that it is off.

## Providers

Figures are from the research notes of 2026-12-10 and must be re-checked before relying on them.

| Provider | GPU in sandbox | Adapter | Notes |
|---|---|---|---|
| Modal | T4, L4, A10, L40S, A100, H100, ... | **shipped** | `block_network`, region pin, volumes, PTY exec. No REST or Rust SDK: JS helper on libmodal. |
| E2B | none | planned as workspace host | egress lists; 1 h (Hobby) / 24 h (Pro) |
| Vercel Sandbox | none stated | planned as workspace host | egress policy, credential brokering |
| Cloudflare Sandbox | none | planned as workspace host | needs a Worker we deploy |
| boat.dev | none | planned as workspace host | EU regions, SSH; no egress control read |
| Sail | none (CPU Sailboxes) | no | its GPU is hosted inference, a third-party hop |
| Runpod Secure, Daytona, Northflank | yes | candidates | REST; egress control unverified |

CPU-only providers need a remote model host, so two providers would see the code; that mode is not built.

## Modal helper

Modal's SDKs are Python, JS and Go over gRPC; there is no REST API. A Rust client has three options: reimplement the gRPC protocol, ship a Go helper, or ship a JS helper. This uses the JS helper (`src/sandbox/modal_helper.mjs`, embedded in the binary): one `node helper.mjs <op>` call per operation, JSON on stdin and stdout. It installs the `modal` npm package into `~/.cache/anyr/sandbox-modal` on first use. Python is not needed; node and npm are.

## Extending

Implement `sandbox::Sandbox` (`create`, `exec`, `pty`, `list`, `destroy`, plus `Caps`: gpu, pty, snapshot, ports, egress_block) and register the name in `sandbox::adapter`. `flow` refuses a request the caps rule out (privacy needs `egress_block`). The test adapter in `src/sandbox/fake.rs` runs the whole flow offline.

## Not verified live

No Modal token was available. Untested against a real account: the helper's libmodal calls (exec with stdin, PTY, list, `regions`, `idleTimeoutMs`), the image build (vLLM base image plus npm-installed agents), vLLM's `/v1/messages` with a given model and tool parser, whether Claude Code accepts the pinned aliases, and whether the self-test hosts fail as expected under `block_network`. The OpenCode config key `autoupdate` follows OpenCode's config; the research notes named `update`. Idle stop relies on Modal's `idleTimeout`, whose exact semantics are unconfirmed.
