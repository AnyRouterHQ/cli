# Proof: per-agent-bindings

Feature: `per-agent-bindings`
Entry points driven: `account use work --agent claude`, `models use stealth/ox-alpha --agent claude`, `claude|grok --dry-run --yes`, `menu --dump-tui` (Home and `agent:claude`), `config unset launcher.claude.account`
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

- `account-claude.txt` / `config-after-account.yaml`: `active_profile: default`, `agents.claude.profile: work`.
- `model-claude.txt` / `config-after-model.yaml`: `agents.claude.default_model: stealth/ox-alpha`, no `[1m]` in the file.
- `claude-dry.txt`: `ANTHROPIC_AUTH_TOKEN=sk-ar-...cccc`, `ANTHROPIC_MODEL=stealth/ox-alpha`.
- `grok-dry.txt`: `ANYROUTER_API_KEY=sk-ar-...dddd` (the grok key, not the default one), args `-m grok-4`.
- `claude-yolo.txt`: `--dangerously-skip-permissions` and `stealth/ox-alpha[1m]`.
- `agent-dump.txt`: `model stealth/ox-alpha  set here`, `account work  set here`, other rows `default`.
- `menu-dump.txt`: the claude row reads `stealth/ox-alpha · work`.
- `unset-account.txt` / `agent-dump-after-reset.txt` / `config-after-reset.yaml`: `account` is back to `default`.
- `config-launch.yaml` is the whole file after the binds: no `tools:` block of defaults.

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
