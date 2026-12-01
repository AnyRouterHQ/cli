# Proof: model-picker

Feature: `model-picker`
Entry points driven: `models --dump-tui`, `models use anyrouter/auto`, `claude --dry-run --yes`, `claude --dry-run --yes --model stealth/ox-alpha[1m] --yolo`, `menu --dump-tui`
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `dump.txt` | 0 | Picker frame with `❯ anyrouter/auto`; no `most used`. |
| `use-auto.txt` | 0 | `anyrouter/auto` saved as the default model. |
| `launch-auto.txt` | 0 | `command:`, key redacted. |
| `ox-alpha-yolo.txt` | 0 | `ANTHROPIC_MODEL=stealth/ox-alpha[1m]` and `"--dangerously-skip-permissions"`. |
| `menu-after.txt` | 0 | Home rows show the model (`stealth/ox-alpha` for claude, `anyrouter/auto` for the rest); no `most used`. |

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
