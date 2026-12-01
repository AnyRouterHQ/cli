# Per-agent model, account, and key

An agent screen binds model, account and args for one coding agent. A row reads `default` when it follows the shared value and `set here` when it has its own; `x` clears it. Launch uses those bindings. A stored per-agent key is used as-is. It does not fall back to the default profile key.

## Sub-features

- `bind-account` pins an account on one agent via `account use <name> --agent <id>` or `config set launcher.<id>.account <name>` without changing `active_profile`.
- `bind-model` pins a caller-supplied catalog id on one agent via `models use <id> --agent <id>` (does not invent ids).
- `launch-key` dry-run of claude vs grok uses each agent's stored key, not the default profile key.
- `agent-dump` shows `set here` on a bound row and `default` on the others. Home shows the bound model and `· <account>` on each row.

## How to get to it (user POV)

- Launcher: `anyr`, highlight an agent, press `c`, then Enter on `model` or `account`. `m` on Home picks the model directly.
- Command: `anyr account use work --agent claude`, `anyr models use stealth/ox-alpha --agent claude`, `anyr config set launcher.claude.account work`.
- One noun: `anyr agents set claude --model stealth/ox-alpha --profile work`, `anyr agents get claude --json`, `anyr agents list --json`, `anyr agents unset claude --model`. A repeat `set` leaves `config.yaml` byte for byte.
- Launch: `anyr claude --dry-run --yes` / `anyr grok --dry-run --yes` (always `--dry-run` here).

## Driving it with control-anyr

Preconditions:

- `control-anyr doctor` is clean.
- Isolated config has profiles `default` and `work`.

- **Bind account.** Run `control-anyr cli --out artifacts/per-agent-bindings/account-claude.txt -- account use work --agent claude`. Exit `0`. Stdout contains `claude` and `work`. Isolated `config.yaml` has `active_profile: default` and `agents.claude.profile: work`.
- **Bind model.** Run `control-anyr cli --out artifacts/per-agent-bindings/model-claude.txt -- models use stealth/ox-alpha --agent claude`. Exit `0`. Config contains `default_model: stealth/ox-alpha` under `agents.claude` and does not contain `stealth/ox-alpha[1m]`.
- **Launch uses bindings.** With a config that gives claude `sk-ar-v1-claude-key-cccc` + `stealth/ox-alpha` and grok `sk-ar-v1-grok-key-dddd`, run `control-anyr cli --out artifacts/per-agent-bindings/claude-dry.txt -- claude --dry-run --yes` and `… grok --dry-run --yes`. Claude stdout has `ANTHROPIC_MODEL=stealth/ox-alpha[1m]` and redacted `…cccc`, not `…aaaa`. Grok stdout has redacted `…dddd`, not `…aaaa`. No agent child.
- **Agent screen.** Run `ANYR_AGENTS=claude,grok ANYR_TUI_SCREEN=agent:claude control-anyr cli --out artifacts/per-agent-bindings/agent-dump.txt -- menu --dump-tui`. Stdout contains `stealth/ox-alpha`, `work` and `set here`. Run Home too (`menu-dump.txt`): the claude row shows `stealth/ox-alpha · work`.
- **Reset.** Run `control-anyr cli -- config unset launcher.claude.account`. The agent screen then reads `default` for `account`.
- **Yolo still works.** `control-anyr cli -- claude --dry-run --yes --key sk-ar-v1-fixture-key-0001 --model "stealth/ox-alpha[1m]" --yolo` prints `--dangerously-skip-permissions`.
- **Proof.** Keep the dry-run files, the dumps, and a copy of `config.yaml` after the binds.

## Gotchas

- `ANYR_NO_CATALOG=1` is on. `models use <id> --agent` must not fetch the catalog.
- Never launch without `--dry-run`.
- Grok is the one agent whose launch is also checked against a fake gateway in `tests/grok.rs`. This recipe never calls the real xAI installer or API.
