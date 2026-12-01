# Proof: accounts-and-config

Feature: `accounts-and-config`
Entry points driven: `whoami`, `config path|open|edit`, `menu --dump-tui` (`account`), `account use`, `auth status --local --json`, `logout` twice
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `whoami.txt` | 0 | `account default`, masked `key`, `base url http://127.0.0.1:9/api`; name and email unavailable (offline). |
| `config-path.txt` | 0 | The isolated `config.yaml`. |
| `config-open.txt`, `config-open-arg.txt` | 0 | A fake `xdg-open` first on `PATH` received the config path. |
| `config-edit.txt` | 2 | No TTY: names the path and says it needs a terminal. |
| `config-edit-pty.txt`, `config-edit-tail.txt` | 0 | On a PTY with `VISUAL` set to a fake editor: `Saved <path>`, `Active account  default`, and the marker line is the last line of the file. |
| `account-dump.txt` | 0 | Account screen with both accounts and the masked key. |
| `account-use.txt`, `whoami-work.txt`, `config-after-use.yaml` | 0 | `active_profile: work` in the file and in `whoami`. |
| `status-local.json` | 0 | Two rows, `default` and `work`, masked keys. |
| `logout.txt`, `logout-again.txt`, `config-after-logout.yaml` | 0, 0 | Second run prints `Already signed out.`. `default` has no `api_key`; `work` keeps its key. |

Not driven: device login and the Sign in screen need a gateway (covered by `tests/cli.rs` and `tests/tty_render.rs` with a fake one).

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
