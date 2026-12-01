# Proof: tui-launcher

Feature: `tui-launcher`
Entry points driven: `menu --dump-tui` (Home, ASCII, `agent:claude`, `account`, `login`), `config --dump-tui`, `menu` with no TTY, `claude --dry-run`, PTY `menu` (`a`, esc, `q`)
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `menu-dump.txt` | 0 | Block mark, `anyr 0.1.45`, a `❯ claude` row with `stealth/ox-alpha`, one row per agent, `not installed` for agents off `ANYR_AGENTS`, hint `↵ launch   m model …`. No fixture key. |
| `menu-ascii.txt` | 0 | `ANYR_ASCII=1`: ASCII mark, `> claude`, `enter launch`. |
| `agent-dump.txt` | 0 | `‹ claude · Claude Code`, rows with `set here` / `default`, the four tiers, `$ anyr config set launcher.claude.model <id>`. |
| `account-dump.txt` | 0 | `‹ Account`, masked key, `default` and `work`, `$ anyr whoami`. |
| `login-dump.txt` | 0 | `‹ Sign in`, `$ anyr login --device`. The dump makes no network call. |
| `config-dump.txt` | 0 | `‹ Settings`, `auto-update`, `MCP gateway`, the config path. |
| `menu-plain.txt` | 0 | No TTY: `account` line, one `anyr <agent>` command per row. |
| `claude-dry-run.txt` | 0 | `command: claude`, key redacted. Did not spawn Claude. |
| `pane.txt`, `pane-account.txt`, `pane-back.txt` | PTY | Home, then the Account screen after `a`, then Home again after esc. |
| `config-after.txt` | — | Config unchanged by browsing. |

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
