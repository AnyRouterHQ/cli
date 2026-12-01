# Proof: help-and-version

Feature: `help-and-version`
Entry points driven: `--help`, empty argv without a TTY, `--version`, `auth --help`, `claude --help`, `login --help`, `task --help`, `nope`
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `help.txt`, `no-args.txt` | 0 | Everyday block with `anyr login` and `anyr claude`, `anyr help --all`. |
| `version.txt` | 0 | Starts with `0.1.45`. |
| `auth-help.txt`, `login-help.txt`, `claude-help.txt`, `task-help.txt` | 0 | Usage blocks; the login page mentions the launcher. |
| `unknown.txt` | 1 | `unknown command "nope"` and a pointer to `--help`. |
| `doctor.txt` | 0 | All `ok` lines. |

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
