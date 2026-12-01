# Proof: routing-filters

Feature: `routing-filters`
Entry points driven: `config set launcher.claude.exacto|tools|context_1m on`, `menu --dump-tui` (`agent:claude`, `agent:opencode`), `models --dump-tui`, `claude --dry-run --yes --model anyrouter/auto|free`
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `set-exacto.txt`, `set-tools.txt`, `set-context_1m.txt` | 0 | The three toggles are commands now. |
| `config-after-toggles.yaml` | — | `agents.claude` has `provider.sort: exacto`, `require_params: tools`, `min_context: 1000000`. `agents.opencode` has none. |
| `agent-dump.txt` | 0 | Claude's screen shows `exacto`, `tools`, `1M ctx` as `on`. |
| `agent-dump-opencode.txt` | 0 | The same rows read `off` for opencode. |
| `models-dump.txt` | 0 | Picker pins `anyrouter/auto`. No `most used`. |
| `claude-auto.txt`, `claude-free.txt` | 0 | `CLAUDE_CODE_EXTRA_BODY` carries `"sort":"exacto"`, `"require_params":["tools"]`, `"min_context":1000000`. Key redacted. |
| `reset-exacto.txt`, `config-after-reset.yaml` | 0 | `provider.sort` is gone from the claude block. |

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
