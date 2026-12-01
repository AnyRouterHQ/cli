# Accounts and config

Accounts and config let a user see which profile is active, switch between saved profiles, find, open and edit the config file, sign in and log out — all against this machine's AnyRouter config, not the operator's home, when driven through the helper.

## Sub-features

- `whoami` shows who is signed in (name and email, or why they are unavailable), the account, a masked key and the default model.
- `config-path` prints the config file path.
- `config-open` hands the file to the system opener, or prints the path when none works.
- `config-edit` opens the file in `$VISUAL`, then `$EDITOR`, on a TTY only.
- `launcher-account` shows the account, credits, masked key and saved accounts, and logs out, switches or adds an account (\`a\` on Home).
- `account-use` switches `active_profile` to a named account.
- `logout` clears the stored key for the active account without printing it. Running it again, or with no config file, prints `Already signed out.` and exits `0`.
- `auth-status-local` lists every saved account from the config file with no network: `anyr auth status --local --json` gives `{active, profiles:[{name, active, key_masked, key_source, has_management_key, default_model}]}`, exit 0 unless the file cannot be read. Plain `auth status --json` keeps its fields and adds the same `profiles` array.
- `auth` verbs `list|add|rename|remove` run the same code as `account`.

## How to get to it (user POV)

- Run `anyr whoami` or `anyr auth status`.
- Run `anyr config path`, `anyr config open` or `anyr config edit`. In the launcher, `s` then `e` (edit) or `o` (open).
- Run `anyr account use <name>` (README: `anyr account use work`).
- Run `anyr logout` or `anyr auth logout`. In the launcher, `a` then `o`.
- Sign in with `anyr login`, `anyr login --device`, or from the launcher (pick an agent while signed out, or `l`).
- Open `anyr config --pick` on a TTY for the Settings screen (see [TUI launcher](./tui-launcher.md)).

## Driving it with control-anyr

Preconditions:

- `control-anyr doctor` is clean.
- Seed config has profiles `default` (active) and `work`.
- Isolated `CONFIG_FILE` from `control-anyr path CONFIG_FILE`.

- **Whoami.** Run `control-anyr cli --out artifacts/accounts-and-config/whoami.txt -- whoami`. Exit code `0`. Stdout has an `account` row with `default` and a masked `key` row (the seed's gateway is a closed local port, so the lookup fails at once and the output says name and email are unavailable). Stdout does not contain `sk-ar-v1-verify-fixture-not-a-real-key`.
- **Config path.** Run `control-anyr cli --out artifacts/accounts-and-config/config-path.txt -- config path`. Exit code `0`. Stdout contains the isolated path from `control-anyr path CONFIG_FILE`.
- **Config open.** Run `control-anyr cli --out artifacts/accounts-and-config/config-open.txt -- config open`. Exit code `0`. Stdout contains the isolated config path. With no system opener on `PATH` it also says no opener worked.
- **Config edit, no TTY.** Run `control-anyr cli --out artifacts/accounts-and-config/config-edit.txt -- config edit`. Exit code `2`. The message names the isolated config path and says it needs a terminal.
- **Config edit, with a fake editor.** Write a script that appends a marker line to its first argument, then run `VISUAL=<script> control-anyr pty run --out artifacts/accounts-and-config/config-edit-pty.txt -- config edit`. The transcript has `Saved` and the config path. The file ends with the marker.
- **Account screen.** Run `ANYR_TUI_SCREEN=account control-anyr cli --out artifacts/accounts-and-config/account-dump.txt -- menu --dump-tui`. Stdout has `‹ Account`, `default`, `work`, the masked key and `$ anyr whoami`.
- **Switch account.** Run `control-anyr cli --out artifacts/accounts-and-config/account-use.txt -- account use work`. Exit code `0`. Stdout contains `work`.
- **Confirm switch.** Run `control-anyr cli --out artifacts/accounts-and-config/whoami-work.txt -- whoami`. Stdout contains `work` and does not contain the full work fixture key.
- **Confirm file.** Copy `$(control-anyr path CONFIG_FILE)` to `artifacts/accounts-and-config/config-after-use.yaml`. The file has `active_profile: work` (or equivalent).
- **Restore default.** Run `control-anyr cli -- account use default`. Follow with `whoami` showing `default`.
- **Logout (optional last).** Only if no later recipe needs the seed key: `control-anyr cli --out artifacts/accounts-and-config/logout.txt -- logout`, then run it again (`logout-again.txt`). Both exit `0`; the second says `Already signed out.`. Combined output does not contain `sk-ar-v1-verify-fixture-not-a-real-key`. The `work` key is untouched. Relogin is not required for help/onboard/dry-run-with-`--key`.
- **Local status.** Run `control-anyr cli --out artifacts/accounts-and-config/status-local.json -- auth status --local --json`. Exit `0`. Two rows, `default` and `work`; no full fixture key in the file.
- **Proof.** Keep `whoami.txt`, `account-use.txt`, `whoami-work.txt`, and `config-after-use.yaml`. They show the same switch from the command output and from the file.

## Gotchas

- `login --key` validates the key against the gateway. Do not use it in this recipe; the seed file already has fixture keys. Device login and the launcher's Sign in screen need a gateway too, so they are covered by `tests/cli.rs` and `tests/tty_render.rs` (fake gateway), not driven here.
- Dummy keys `sk-ar-v1-test` / `sk-ar-v1-testkey` / `sk-ar-v1-test-key` are treated as absent. Seed keys must not be those literals.
- `whoami --json` is the stable parse form if human columns shift. Keys: `account`, `user{name,email}`, `key_masked`, `default_model`, `config_path`, `base_url`, plus `identity_error` only when the lookup failed. A missing key exits 4.
- Non-TTY `anyr config` (no `--dump-tui`) prints status, not a picker. Do not expect `Pick 1-`.
- `config edit` and `config open` can create the config file when it is missing. Run them only against the isolated home.
- Never run these commands without `ANYROUTER_HOME` / `control-anyr`; they would rewrite `~/.anyrouter/config.yaml`.
