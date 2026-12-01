# Routing filters (exacto, tools, 1M ctx)

Each agent screen has Exacto / require-tools / ≥1M-context rows. Values persist per agent in `config.yaml` using AnyRouter preset field names (`provider.sort`, `require_params`, `min_context`), and launch forwards them on the request. `anyr config set launcher.<agent>.exacto|tools|context_1m on|off` writes the same fields. The default model stays `anyrouter/auto`.

## Sub-features

- `toggles-persist` writes exacto / tools / 1M ctx per agent in `agents.<id>` without changing sibling agents.
- `launch-sends` dry-run of `anyr claude --model anyrouter/auto` (and `anyrouter/free`) includes `CLAUDE_CODE_EXTRA_BODY` with those fields.
- `agent-screen` shows the three rows as `on` or `off` on the agent's screen.
- `picker-auto` still pins `anyrouter/auto` and does not dump most-used models.

## How to get to it (user POV)

- Launcher: `anyr`, highlight an agent, press `c`, then Enter on `exacto` / `tools` / `1M ctx`. `x` resets the row.
- Command: `anyr config set launcher.claude.exacto on`, `… tools on`, `… context_1m on`.
- Launch: `anyr claude --model anyrouter/auto --dry-run --yes` (always `--dry-run` here). Same for `anyrouter/free`.
- `--yes` / `--ok` keep the stored routing settings.

## Driving it with control-anyr

Preconditions:

- `control-anyr doctor` is clean.
- Isolated config has profiles `default` and `work`.
- Helper sets `ANYR_NO_CATALOG=1`. Do not invent catalog ids. Do not use ox-alpha.

- **Toggle by command.** Run `control-anyr cli -- config set launcher.claude.exacto on`, then `… tools on` and `… context_1m on`. Each exits `0`. Copy `$(control-anyr path CONFIG_FILE)` to `artifacts/routing-filters/config-after-toggles.yaml`. `agents.claude` has `provider.sort: exacto`, `require_params: tools`, `min_context: 1000000`. `agents.opencode` has none of them.
- **Agent screen.** Run `ANYR_TUI_SCREEN=agent:claude control-anyr cli --out artifacts/routing-filters/agent-dump.txt -- menu --dump-tui`. Exit `0`. Stdout has `exacto`, `tools` and `1M ctx` rows that read `on`, and does not contain `most used`. Run it with `agent:opencode` for `agent-dump-opencode.txt`: the same rows read `off`.
- **Models dump.** Run `control-anyr cli --out artifacts/routing-filters/models-dump.txt -- models --dump-tui`. Exit `0`. Stdout contains `anyrouter/auto`. Stdout does not contain `most used`.
- **Launch sends constraints.** Run `control-anyr cli --out artifacts/routing-filters/claude-auto.txt -- claude --dry-run --yes --model anyrouter/auto` and `… --model anyrouter/free` (`claude-free.txt`). Exit `0`. Stdout contains `CLAUDE_CODE_EXTRA_BODY=`, `"sort":"exacto"`, `"require_params":["tools"]`, `"min_context":1000000`. No agent child. Fixture key redacted.
- **Reset.** Run `control-anyr cli -- config set launcher.claude.exacto off`. The claude block no longer has `provider.sort`.
- **Proof.** Keep the dry-run files, `agent-dump.txt`, and the config copy.

## Gotchas

- `--yes` / `--ok` without `--dry-run` starts Claude. Skip that.
- Do not invent model ids. Real presets are `anyrouter/auto` and `anyrouter/free`.
- Routing is per agent. Toggling claude must not rewrite another agent.
- Restore the seed config after this recipe (it changes `agents.claude`).
