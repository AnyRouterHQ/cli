# TUI launcher

On a TTY, `anyr` opens one launcher. Home has a logo, the account and credits, and one list of coding agents; Enter launches the focused agent (signing in first when signed out). `c` opens that agent's screen, `a` the account, `s` the settings. Every screen shows the command that does the same thing. `--dump-tui` prints one ANSI-free frame of a screen for tests and pipes.

## Sub-features

- `home-dump` prints Home: the mark, `anyr 0.1.`, the account line, one row per agent, and the key hint.
- `home-signed-out` says `not signed in` and `press l to sign in`; the first hint is `↵ sign in and launch`.
- `agent-dump` prints one agent's rows (model, account, args, yolo, exacto, tools, 1M ctx, and the four Claude tiers) with `default` or `set here`, and the `$ anyr config set …` line.
- `account-dump` prints user, credits, masked key, gateway and every saved account.
- `settings-dump` prints model, agent, auto-update, channel, MCP gateway and the config file path.
- `login-dump` prints the Sign in screen and its `$ anyr login --device` line.
- `ascii-dump` with `ANYR_ASCII=1` has no byte above 0x7F.
- `menu-no-tty` prints the agent list as plain text, one command per row, and exit `0`.
- `menu-quit` (PTY) leaves the launcher with `q` without launching an agent.

## How to get to it (user POV)

- Run `anyr` or `anyr menu` on a TTY.
- Run `anyr menu --dump-tui` (or `ANYR_TUI_DUMP=1`) to print one frame and exit. `ANYR_TUI_SCREEN=home|agent:<id>|account|settings|login` picks the screen.
- Run `anyr config --pick` or `anyr config --dump-tui` for Settings.
- Keys: ↑↓ / j k move, ↵ act, `m` model, `c` configure, `a` account, `s` settings, `l` sign in, `?` keys, `q` / esc back or quit.
- `TERM=dumb` or `ANYR_TUI=0` gives numbered lines instead of the fullscreen screen.

## Driving it with control-anyr

Preconditions:

- `control-anyr doctor` is clean.
- Isolated config contains the fixture `default` profile.
- Helper sets `ANYR_AGENTS=claude,opencode` unless a recipe overrides it.

- **Home dump.** Run `control-anyr cli --out artifacts/tui-launcher/menu-dump.txt -- menu --dump-tui`. Exit code `0`. Stdout has no ESC (`\x1b`). Stdout contains `anyr 0.1.`, `claude`, `↵ launch` and `q quit`. Stdout does not contain `verify-fixture-not-a-real-key` or `codex`.
- **ASCII dump.** Run `ANYR_ASCII=1 control-anyr cli --out artifacts/tui-launcher/menu-ascii.txt -- menu --dump-tui` (export the variable for that one command). Exit `0`. Stdout contains `> claude` and `enter launch`, and every byte is below 0x80.
- **Agent screen.** Run `ANYR_TUI_SCREEN=agent:claude control-anyr cli --out artifacts/tui-launcher/agent-dump.txt -- menu --dump-tui`. Stdout contains `‹ claude · Claude Code`, `model`, `set here` (the seed binds claude to `stealth/ox-alpha`) and `$ anyr config set launcher.claude.model`.
- **Account screen.** Same with `ANYR_TUI_SCREEN=account`, output `account-dump.txt`. Stdout contains `‹ Account`, `default`, `work` and `$ anyr whoami`. The full fixture key is absent.
- **Settings screen.** Run `control-anyr cli --out artifacts/tui-launcher/config-dump.txt -- config --dump-tui`. Stdout contains `‹ Settings`, `auto-update`, `MCP gateway` and the isolated config path (it may be cut with `…` at 80 columns).
- **Sign-in screen.** Same with `ANYR_TUI_SCREEN=login`, output `login-dump.txt`. Stdout contains `‹ Sign in` and `$ anyr login --device`. The dump makes no network call, so it shows `Contacting AnyRouter…`.
- **No TTY.** Run `control-anyr cli --out artifacts/tui-launcher/menu-plain.txt -- menu`. Exit `0`. Stdout has an `account` line and one `anyr <agent>` command per row.
- **Interactive launcher (optional).** Run `control-anyr pty start -- menu`, then `control-anyr pty capture --path artifacts/tui-launcher/pane.txt`. The pane shows `❯ claude` and the key hint. Send `a` and capture `pane-account.txt`, send `Escape`, then `q`, then `control-anyr pty stop`. Do not press Enter on a launch row (that launches an agent unless `--dry-run`).
- **Dry run.** `control-anyr cli --out artifacts/tui-launcher/claude-dry-run.txt -- claude --dry-run --yes --key sk-ar-v1-fixture-key-0001` shows the command Enter would run.
- **Proof.** Keep the dumps. They identify this binary's screens without attaching a fullscreen TTY.

## Gotchas

- `ANYR_AGENTS` overrides PATH detection. An agent that is not on the list shows `not installed`; Enter offers its install command.
- Dump mode is not a TTY session. Do not claim keybindings work from `--dump-tui` alone; use `pty` for ↑↓ / Enter.
- Credits show `…` while loading and stay so in a dump, which never calls the network.
- `COLUMNS` and `LINES` size the dump (80x24 by default). The frame is cut to that width.
- Do not press Enter on a launch row in the PTY without `--dry-run`. That launches an agent.
- Codex is not an agent any more. `anyr codex` exits 2.
