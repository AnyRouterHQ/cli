# Launcher redesign: design spec

Status: design only, no Rust changed. Base: `origin/main` at `db20aaa` (0.1.45). Branch: `feat/launcher-redesign`.

Goal, from the owner: "redesign the CLI launcher, current is not make sense. Deep research to keep it simple and the best UX of launcher."

The smallest change that meets it: one launcher model with one home screen, driven by one agent table, with every action also reachable as a command. Codex goes. Grok stays. The launch path from #298 (`LaunchPlan` in `src/cmd/launch.rs`) is not touched.

## 1. Gap analysis

Evidence comes from reading the code and from running `target/debug/anyr` with a fresh `ANYROUTER_HOME` in tmux at 80x24 and 40x20, with `TERM=dumb`, `NO_COLOR=1`, `ANYR_TUI=0`, and with stdin and stdout piped.

| # | Requirement | State | Evidence |
|---|---|---|---|
| 1 | Render a logo | Missing in the launcher | A test asserts the launcher has no logo (`src/tui/view.rs:1118`). The marks exist (`src/term.rs:177`, `:187`). `print_brand_header` and the PNG and Sixel path have no caller (`src/term.rs:189-430`). |
| 2 | Config per agent, or one shared config | Exists in the file and the CLI, partial in the TUI | Schema has both: `profiles.<active>.default_model` and `agents.<id>.*` (`src/config.rs:57-76`, `:120-130`). CLI: `config set launcher.<agent>.*` (`src/cmd/settings.rs:30-47`), covered by `tests/launcher_settings.rs`. TUI: 13 tabs that overflow 80 columns (`src/cmd/config_tui.rs:231`), plus a second copy of five settings on the home screen (`src/cmd/menu.rs:571`). The exacto, tools and 1M toggles have no command (`src/cmd/models.rs:432`). |
| 3 | Show the config path, open it, edit it | Path exists, open and edit are missing | `anyr config path` works off a terminal (`src/cmd/config_tui.rs:1224`). The launcher never shows the path. `config edit` and `config open` exit 2 as unknown (`src/cmd/config_tui.rs:1298`). |
| 4 | Clean in every terminal | Partial | Handled: `NO_COLOR` and `TERM=dumb` (`src/term.rs:23-33`, `src/tui/theme.rs:10`), no TTY prints help (`src/cmd/dispatch.rs:940`). Gaps: 24-bit color only (`src/tui/theme.rs:5`, `src/term.rs:10-21`), no ASCII fallback, rows clipped with no scroll mark at 40x20, four different renderings (section 1.1). |
| 5 | Log in and out, in the launcher or by device flow | Partial | CLI exists: `login` with `--device`, `--paste`, `--key -` (`src/auth.rs:363`, `src/cmd/login.rs:160`), `logout` (`src/cmd/account.rs:13`). Launcher: a `login` row only when signed out, and the frame freezes during the HTTP call (`src/cmd/menu.rs:767`). No log out, no add account. `logout` with no config file exits 4 (`src/cmd/account.rs:18`). `login` off a terminal answers "run `anyr login`" (`src/key.rs:421`). |
| 6 | Check credits, show the current account | Partial | Two header lines, account and credits (`src/cmd/menu.rs:121-129`). No masked key, plan or account list in the launcher. `whoami` and `credits` exist (`src/cmd/status.rs:357`, `src/cmd/usage.rs`). |
| 7 | Pick and launch any agent, drop codex, check grok | Exists, codex still listed | `src/cmd/menu.rs:529`, `src/cmd/launch.rs:176`. Agents that are not installed hide behind an `install…` dialog (`src/cmd/menu.rs:614`). |
| 8 | Tests and e2e for every feature | Partial | Present: `tests/tty_render.rs:467`, `:506`, `tests/launcher_noninteractive.rs`, frame tests in `src/tui/view.rs`, `tests/grok.rs`. Absent: logo, color depth, ASCII, `config edit` and `open`, login and logout inside the launcher, narrow clipping. |

### 1.1 What does not make sense today

| # | Problem | Evidence |
|---|---|---|
| P1 | Four launchers for one job, with different actions in each | Fullscreen palette (`src/cmd/menu.rs:99`), inline HUD under `ANYR_TUI=0` (`:458`), a numbered prompt under `TERM=dumb` (`src/term.rs:684`), a non-native copy (`src/cmd/menu.rs:172`, `:249`). The HUD row `Config` prints status and opens nothing (`:678`). |
| P2 | The home screen mixes launching with settings | 13 rows and a filter box to choose among 5 agents. Five `configure · <agent>` rows change target as the cursor moves (`src/tui/state.rs:444`). Three of them are routing terms: exacto, tools, 1M ctx. |
| P3 | Actions are strings parsed with `starts_with` | `"Launch claude"`, `"Toggle exacto grok"` (`src/cmd/menu.rs:657-774`, `src/tui/state.rs:548-590`). Four branches have no producer: `Launch coding agent…`, `Switch agent`, `Agent onboard prompt…`, `Login / add key`. |
| P4 | One agent is described in nine places | `src/install.rs:18` and `:94`, `src/spawn.rs:163`, `src/registry.rs:30`, `src/mcp_wiring.rs:60`, `src/help.rs:239` and `:365`, `src/term.rs:440`, `src/cmd/dispatch.rs:285` and `:322`, `src/cmd/portable.rs:17`. |
| P5 | A signed-in user cannot see who they are, log out, or find the config file from the launcher | Home shows `account default` and `credits` only. |
| P6 | Small terminals lose rows | At 40x20 the credits line, `config…` and `quit` are cut off, and the hint ends in `↵ …`. |
| P7 | The settings screen shows launch internals | A `MAPPING` section lists `base URL env`, `auth env`, `model env` and `URL suffix` for each agent. |
| P8 | Off a terminal, `anyr menu` prints labels nobody can run | Output is `Launch claude / Config / Models / Quit` (`src/cmd/menu.rs:312-327`). |
| P9 | The config file is mostly defaults | The first write adds a `tools:` block of about 85 lines for all 12 agents (`src/config.rs:919-923`). Saved defaults then outrank later releases. `src/spawn.rs:906` records one such case for grok. |
| P10 | Hints disagree | `whoami` says `anyr auth login`, other commands say `anyr login`. The HUD footer names a `--ok` flag with no context (`src/cmd/menu.rs:290`). |

## 2. Research that changed a decision

| Source | Finding | Decision |
|---|---|---|
| `ollama launch` ([docs](https://docs.ollama.com/cli)) | Bare command is interactive. `ollama launch claude --model m` is direct. `--config` configures without launching. | Home is the agent list and Enter launches. Each agent has a config screen. Every step has a flag. |
| clig.dev | "Only use prompts or interactive elements if stdin is an interactive terminal." Color is off for `NO_COLOR`, `TERM=dumb` and non-TTY. "Do not read secrets directly from flags." | No TTY means no launcher and no prompt. Pasted keys are read hidden. Help keeps recommending `--key -`. |
| gh ([environment](https://cli.github.com/manual/gh_help_environment)) | Editor order is `GH_EDITOR`, `GIT_EDITOR`, `VISUAL`, `EDITOR`. `gh auth login` prints a one-time code and a URL. | Editor order is `$VISUAL`, then `$EDITOR`, then a platform default. The login screen shows the URL and the code as text the user can select. |
| stripe ([config](https://docs.stripe.com/cli/config)) | `stripe config --edit` opens the file in the default editor. | Add `anyr config edit`. anyr uses verbs under `config` already, so it is a verb, not a flag. |
| opencode, Claude Code, Crush | A small block mark at the top left, one list, a one-line key hint at the bottom. | Same layout. No centered card, no borders. |

## 3. Grok verdict: keep

| Check | Result |
|---|---|
| `cargo test --locked --test grok` | 1 passed |
| Installed CLI | `grok 1.0.92 (b06756fd6256) [stable]`. The test emulates 1.0.52. |
| Variables anyr sets, searched in the 1.0.92 binary with `strings` | `GROK_MODELS_BASE_URL` 9 hits, `GROK_AUTH_PROVIDER_COMMAND` 9, `GROK_HOME` 50, `GROK_CODE_XAI_API_KEY` 8 |
| Flags | `grok --help` lists `-m, --model` and `--no-plan`, the two anyr uses (`src/spawn.rs:1667`, `src/help.rs:242`) |
| `anyr grok --model anyrouter/free --dry-run --json` | exit 0, `args: ["-m","anyrouter/free"]`, env has `GROK_HOME`, `GROK_AUTH_PROVIDER_COMMAND`, `GROK_MODELS_BASE_URL`, and unsets `XAI_API_KEY` and `GROK_CODE_XAI_API_KEY` |
| Real launch against a local fake gateway: `anyr grok --model anyrouter/free -- -p "…"` | exit 0, printed `pong`. The gateway logged `GET /api/v1/models` and `POST /api/v1/chat/completions` from `grok-shell/1.0.92` with the AnyRouter key and model `anyrouter/free`. |
| Installer and docs | `https://x.ai/cli/install.sh` returns 200 (30,491 bytes). `https://docs.x.ai/build/overview` returns 200. |

Grok is not an npm package. xAI ships it through the install script, so there is no `npm view` to run. Follow-up, not required: README line 716 still says "grok 1.0.52".

## 4. Codex removal inventory

`rg -i codex` finds 395 lines in 80 files outside `CHANGELOG.md`. Codex stops being an agent id everywhere.

| Area | Sites | Action |
|---|---|---|
| Agent tables | `src/install.rs:20`, `:102-107`; `src/spawn.rs:175-184`; `src/registry.rs:31`; `src/term.rs:443`; `src/help.rs:241`, `:366`; `src/cmd/dispatch.rs:285`, `:322` | Gone once the row leaves the agent table (section 5.1) |
| Codex-only launch code | `src/spawn.rs:1693-1702` (`-c model=` and context window in `model_args_for`), `:1807-1828` (`-c model_providers.anyrouter.*` in `provider_args_for`) | Delete |
| MCP at launch | `src/mcp_wiring.rs:43-44`, `:62`, `:551-552`, `:646` (`Strategy::CodexOverrides`, `codex_args`) | Delete |
| `anyr mcp add codex` | `src/cmd/mcp.rs:16`, `:90`, `:208-211`, `:262-265`; `src/completion.rs:96`; `assets/help/mcp.txt:6`, `:10`; README 349 | Delete. Owner decision D1: this edits Codex's own file and launches nothing, so it is the one piece that could stay. Keep it as its own hunk. |
| Portable flags | `src/cmd/portable.rs:17`, `:174` (`CODEX_LEVELS`), 14 table entries from `:198` to `:703` | Delete entries |
| Delegate | `src/cmd/delegate.rs:11`, `:16`; `assets/help/delegate.txt:5`, `:9`, `:15` | Targets become `claude|opencode` |
| Help and copy | `src/help.rs:151`; `src/auth.rs:410`; `src/cmd/models.rs:561`; `assets/help/config.txt:22`, `keys.txt:37`, `models.txt:8`, `account.txt:14` | Replace examples with `opencode` |
| README | 19 lines: 11, 21, 122, 161, 349, 385, 390, 607, 639, 681-695, 701, 716, 725-729, 792 | Remove the column and row, swap examples |
| Unit tests in `src` | `spawn.rs:2045-2069`, `:2155`, `:2437`, `:2812`, `:3121`; `mcp_wiring.rs:747-842`, `:1002`, `:1034`; `portable.rs:1249-1369`; `cmd/mcp.rs:506-575`; `key.rs:640-678`; `install.rs:428-430`; `cmd/settings.rs:366-426`; `cmd/menu.rs:942-967`; `cmd/login.rs:202-285`; `tui/state.rs:746-905`; `tui/view.rs:815`, `:1100`, `:1169`, `:1198`; `autoupdate.rs:1027`; `completion.rs:279` | Delete codex-only cases. Where codex is only a sample id, use `opencode`. |
| Drift and contract tests | `src/cmd/dispatch.rs:983` (completion drift), `src/registry.rs:751`, `tests/json_contract.rs:22` | Remove the id. The drift test then reads the agent table. |
| Integration tests | `tests/launcher_passthrough.rs` (49), `agent_keys.rs` (31), `cli.rs` (12), `mcp_auto.rs` (9), `mcp.rs` (8), `launcher_settings.rs` (5), `delegate.rs` (5), `agents_cmd.rs` (5), `e2e.rs` (3), `tty_render.rs` (2), `launch_scripted.rs`, `e2e_live.rs`; `tests/fake-agent.py` (3), `tests/fake-mcp-agent.py` (3) | Same rule |
| Verify skill | `.agents/skills/verify-anyr/`: `SKILL.md`, `control-anyr`, `seed-config.yaml`, `features/*.md`, about 40 files under `artifacts/` | Update text, regenerate artifacts in the last commit |
| Config file | `src/config.rs:1048-1055`, `:1121`, `:1412-1434` (tests that read codex keys) | Keep. They prove the file still reads. |
| Not touched | `CHANGELOG.md`, `plans/cli-redesign/index.html`, `plans/cli-ux-v2.md` | History |
| `src/launch_cache.rs` | No codex reference | Nothing to do |

Rules for the shared `~/.anyrouter/config.yaml`. The TS CLI still knows codex (`packages/cli/lib/anyrouter-cli.mjs:51`), so the keys must survive.

| Key in the file | On read | On write |
|---|---|---|
| `tools.codex.*` | Parsed as an unknown tool id. `parse_config` already keeps unknown ids (`src/config.rs:780-791`). | Written back with the same values |
| `agents.codex.*` | Kept in `Config.agents` | Written back |
| `last_tool: codex`, `profiles.*.default_tool: codex` | Kept as strings. The launcher treats an id that is not in the agent table as "no preference". | Written back until the user launches or picks another agent |

`anyr codex` exits 2 with `error: anyr no longer launches codex` and a hint that lists the agents. No alias and no fallback.

## 5. Design

### 5.1 Data shape B: one agent table

New `src/agents.rs`, built on every target. It replaces the nine sites in P4. Adding or removing an agent is one row.

```rust
pub struct Agent {
    pub id: &'static str,              // canonical id, also the command: `anyr <id>`
    pub name: &'static str,            // "Claude Code"
    pub aliases: &'static [&'static str], // ["cc"]
    pub bin: &'static str,             // default executable
    pub path_env: &'static str,        // ANYROUTER_CLAUDE_PATH
    pub install: &'static str,
    pub docs: &'static str,
    pub wire: Wire,                    // the defaults `spawn::builtin` returns today
    pub mcp: crate::mcp_wiring::Strategy,
    pub help_example: &'static str,    // "--verbose"
    pub tint: Tint,                    // one enum, mapped to ANSI and to ratatui
}
pub struct Wire {
    pub base_url_env: &'static str, pub auth_env: &'static str,
    pub model_env: Option<&'static str>, pub base_suffix: &'static str,
    pub shadow_env: Option<&'static str>, pub gateway_discovery: bool,
}
pub const AGENTS: &[Agent] = &[/* claude, opencode, pi, fx, grok, pool, qwen, goose, aider, crush, kilo */];
pub fn agent(name: &str) -> Option<&'static Agent>;   // id or alias
```

| Reader today | Becomes |
|---|---|
| `install::KNOWN_AGENTS`, `install::tool_hint` | `AGENTS` iteration, `agent(id)` fields |
| `spawn::builtin`, `spawn::canonical_tool` agent arms | `ToolConfig::from(&agent.wire)`, `agent(name).map(|a| a.id)` |
| `registry::LAUNCHERS`, `mcp_wiring::LAUNCHERS` | Derived from `AGENTS` |
| `help.rs` labels and examples, `term::tool_color` | `agent.name`, `agent.help_example`, `agent.tint` |
| `dispatch::COMMANDS` launch rows, `cmd_kind` launch arms, `settings::known_agent` | Derived from `AGENTS` |

Out of scope: the per-agent hooks in `src/spawn.rs` (`prepare_grok_home`, `prepare_fx_settings` and the `tool_name == "pi"` checks) and the flag table in `src/cmd/portable.rs`. They stay keyed by id. A drift test checks that every id they name is in `AGENTS`.

Display order is the row order: claude, opencode, pi, fx, grok, pool, qwen, goose, aider, crush, kilo.

### 5.2 Data shape A: launcher state machine

New `src/launcher/`. `mod.rs` and `view.rs` have no ratatui or crossterm import, so they also build for wasm and the non-native copy in `src/cmd/menu.rs:171-288` goes away.

```rust
pub enum Screen { Home, Agent(&'static Agent), Account, Settings, Login(Login) }
pub enum Login { Starting, Waiting { uri: String, code: String, opened: bool, expires_at: u64 }, Failed(String) }
pub enum Modal { Help, Confirm { question: String, yes: Effect }, Input { field: Field, text: String, hidden: bool } }
pub enum Remote<T> { Loading, Ready(T), Failed(String) }

pub struct Launcher {
    pub screen: Screen, pub modal: Option<Modal>,
    pub cursor: usize, pub home_cursor: usize,
    pub facts: Facts,                      // replaced whole after every save
    pub identity: Remote<Identity>, pub credits: Remote<String>,
    pub resume: Option<&'static Agent>,    // agent to launch once login succeeds
    pub notice: Option<String>,            // one line under the header
}
pub struct Facts {                         // Facts::gather(&Config, env, probe) is pure
    pub version: &'static str, pub config_path: PathBuf,
    pub signed_in: bool, pub active: String, pub key_masked: String,
    pub accounts: Vec<AccountRow>, pub default_model: String,
    pub rows: Vec<AgentRow>,               // installed first, preferred agent first
    pub auto_update: bool, pub channel: String, pub mcp_auto: Option<bool>,
}
pub struct AgentRow {
    pub agent: &'static Agent, pub path: Option<PathBuf>,   // None: not installed
    pub model: Value, pub account: Value, pub args: Vec<String>, pub yolo: bool,
    pub exacto: bool, pub tools: bool, pub context_1m: bool,
}
pub enum Value { Inherited(String), Own(String) }

pub enum Msg { Key(Key), Tick, Reloaded(Facts), Identity(Remote<Identity>), Credits(Remote<String>),
               DeviceStarted(Result<DeviceStart, String>), DeviceDone(Result<String, String>) }
pub enum Effect { None, Quit, Launch(&'static Agent), Install(&'static Agent),
                  PickModel(Option<&'static Agent>), PickAccount(Option<&'static Agent>),
                  Set(Setting, Option<String>), SwitchAccount(String),
                  StartLogin { account: Option<String> }, CancelLogin, PasteKey(String),
                  Logout(String), Refresh, EditConfig, OpenConfig, OpenDashboard }

pub fn update(m: &mut Launcher, msg: Msg) -> Effect;   // no I/O
pub fn view(m: &Launcher, caps: &Caps) -> Vec<Styled>; // no I/O, one Styled per screen row
```

`Styled` and `Tone` move from `src/tui/table.rs:7` and `src/tui/state.rs:197` to `src/term.rs`, because `src/tui` is native only (`src/lib.rs`).

`Setting` is the existing enum in `src/cmd/settings.rs:30`. The launcher and `anyr config set` share its one writer, `settings::set` (`:152`), so a row in the launcher and its command cannot differ. Four variants are new: `Account(agent)`, `Exacto(agent)`, `Tools(agent)`, `Context1m(agent)`.

Transitions. One table, `KEYS: &[(ScreenKind, Key, &str /*hint*/, fn(&Launcher) -> Step)]`, feeds `update`, the footer and the `?` overlay, so a hint cannot name a key that does nothing.

| Screen | Key | Result |
|---|---|---|
| any | `↑` `↓` `k` `j` `Ctrl-P` `Ctrl-N` | Move the cursor, list scrolls |
| any | `?` | `Modal::Help`, every key for this screen |
| any | `Ctrl-C` `Ctrl-D` | `Quit`, exit 0 |
| any, modal open | `Esc`, `Enter`, `y` | `Esc` closes the modal. `Enter` or `y` accepts a `Confirm` and returns its effect. `Enter` submits an `Input`. |
| Home | `Enter` on an installed agent | Signed in: `Launch(agent)`. Signed out: `resume = agent`, go to Login. |
| Home | `Enter` on an agent that is not installed | `Confirm` with the install command, then `Install(agent)` |
| Home | `m` | `PickModel(Some(agent))` |
| Home | `c` or `→` | `Screen::Agent(agent)` |
| Home | `a` | `Screen::Account` |
| Home | `s` | `Screen::Settings` |
| Home | `l`, signed out only | `Screen::Login` |
| Home | `q` `Esc` | `Quit` |
| Agent | `Enter` | Edit the row: picker for model and account, `Input` for args, toggle for the rest |
| Agent | `x` | `Set(setting, None)`: back to the shared default |
| Account | `Enter` on an account | `SwitchAccount(name)` |
| Account | `n` | `Input` for a name, then Login for that account |
| Account | `o` | `Confirm`, then `Logout(active)` |
| Account | `r` | `Refresh`: identity and credits go back to `Loading` |
| Account | `d` | `OpenDashboard` |
| Settings | `Enter` | Edit the row. On the config file row: `EditConfig`. |
| Settings | `e` / `o` | `EditConfig` / `OpenConfig` |
| Settings | `x` | Reset the row |
| Login | entered | `StartLogin`. `DeviceStarted` moves to `Waiting`. `DeviceDone(Ok)` saves, returns, and launches `resume` if set. |
| Login | `p` | `Input` with `hidden: true`, then `PasteKey` |
| Agent, Account, Settings, Login | `Esc` `←` `q` | Back to Home. On Login this also sends `CancelLogin`. |

Drivers. `src/cmd/menu.rs` shrinks to gather facts, pick a driver, then loop: read a `Msg`, call `update`, run the `Effect`.

| Driver | File | When | Input |
|---|---|---|---|
| Fullscreen | `src/launcher/live.rs`, native only, reuses `tui::live::LiveTerminal` | TTY and the frame fits | Raw keys. No mouse capture, so the login URL and the config path stay selectable. |
| Line | `src/launcher/line.rs`, every target | `TERM=dumb`, `ANYR_TUI=0`, under 28 columns or 8 rows, non-native build | One typed line per step. `3` is cursor 3 then Enter. `m3` is cursor 3 then `m`. |
| None | `src/cmd/menu.rs` | stdin or stdout is not a TTY | Bare `anyr` prints short help. `anyr menu` prints the Home frame as plain text with a real command on each row. |

Behavior that carries over unchanged: the equivalent command printed on exit (`src/cmd/menu.rs:350-355`, `:418`), `autoupdate::on_startup` before a launch (`:671`) and `spawn_periodic_check` (`:333`), `warm_picker_catalog` and `kick_credits_refresh` (`:343-344`), `persist_tool_command` after an install (`:644`), `ANYR_AGENTS` (`src/install.rs:35`), `--tool` (`src/cmd/dispatch.rs:812`), `--dump-tui`. `anyr config --pick` opens the launcher on Settings. `ANYR_TUI_SCREEN=home|agent:<id>|account|settings|login` picks the dumped screen and replaces `ANYR_TUI_TAB`.

### 5.3 Config: shared defaults with per-agent overrides

Choice: one shared config, and an agent overrides a value only when the user sets it there. The schema already has this shape, so no field is added or renamed, and `tests/launcher_settings.rs` passes unchanged apart from the sample id.

| Level | Where in `config.yaml` | Launcher | Command |
|---|---|---|---|
| Shared | `profiles.<active>.default_model`, `default_tool`, `auto_update`, `channel`, `mcp.auto` | Settings | `models use`, `config set launcher.agent|update.auto|update.channel|launcher.mcp_auto` |
| Agent | `agents.<id>.default_model|profile|args`, `provider.sort`, `require_params`, `min_context`, `tools.<id>.yolo`, `profiles.<active>.claude_<tier>` | Agent screen. A row shows `default` or `set here`. `x` resets. | `config set launcher.<id>.model|account|args|yolo|exacto|tools|context_1m`, `launcher.claude.<tier>` |
| File only | `tools.<id>.command|base_url_env|auth_env|model_env|base_suffix` | Not shown | `anyr config edit` |

The config file. `serialize_config` writes a `tools.<id>` key only when its value differs from the agent table, or from an empty `ToolConfig` for an id that is not in the table. A new login then writes about 5 lines, not 90. The TS CLI merges file values over its own defaults (`anyrouter-cli.mjs:474-488`), so a short block reads the same there.

| Command | Behavior |
|---|---|
| `anyr config path [--json]` | Exists. Prints the absolute path, with or without a TTY. |
| `anyr config edit` | New. Editor is `$VISUAL`, then `$EDITOR`, then the default: `open -t` on macOS, `notepad` on Windows, the first of `sensible-editor`, `nano`, `vi` elsewhere. The value is split with `config::split_args` so `code -w` works. A missing file is created empty with mode 0600. After the editor exits, anyr reads the file again and prints `Saved <path>` and the active account. Off a TTY: exit 2 with the path in the hint. |
| `anyr config open` | New. Hands the path to the system opener that `auth::open_url` uses (`src/auth.rs:169`). If none works, prints the path and suggests `config edit`, exit 0. |
| Settings, `e` or `o` | Leaves the alternate screen, runs the same code, returns, sends `Reloaded`. |

### 5.4 Logo, glyphs and color

No image protocol and no new crate. `Caps::detect(env, is_tty, cols, rows)` in `src/term.rs` is pure and returns `{ mode, color, glyphs, layout }`.

```text
Unicode, 3 rows          ASCII, 4 rows          One line
(TUI_MARK_LINES)
                            _    ___            ▲ anyr
    ▄▄ ▄▄▄                 /_\  | _ \           ^ anyr  (ASCII)
  ▄█▀▀█▄▄█▀               / _ \ |   /
 ▀▀    ▀▀▀▀              /_/ \_\|_|_\
```

| Property | Rule |
|---|---|
| `glyphs` | ASCII when `ANYR_ASCII=1`, or `TERM=dumb`, or on Unix when the first non-empty of `LC_ALL`, `LC_CTYPE`, `LANG` lacks `utf`. Otherwise Unicode. Two constant `Glyphs` values hold the cursor, dots, rule, arrows and ellipsis. `view` ends with one fold: in ASCII mode `…` becomes `...`, `·` becomes `-`, any other non-ASCII char becomes `?`. |
| `color` | `None` when `NO_COLOR` is set, `TERM=dumb`, or stdout is not a TTY. `True` when `COLORTERM` is `truecolor` or `24bit`, or `WT_SESSION` is set. `C256` when `TERM` contains `256color`. Otherwise `C16`. One `Palette` constant per depth replaces the RGB literals in `src/tui/theme.rs`. `term::paint` maps its 12 constants through the same table. |
| Selection | Cursor glyph plus bold in every mode. Background tint only when color is on. |
| `layout` | `Full` at 60 columns and 18 rows or more: 3-row logo, name column. `Compact` below that: one-line mark, no name column. Below 28 columns or 8 rows: line driver. |
| Every line | Cut to the width with `term::truncate`. A list longer than its space shows `↑ n more` and `↓ n more`. |

| Terminal | Driver | Color | Glyphs | Logo |
|---|---|---|---|---|
| kitty, iTerm2, Ghostty, WezTerm, Alacritty, VS Code, Windows Terminal | Fullscreen | True | Unicode | Block |
| Apple Terminal, `xterm-256color` over SSH, tmux or screen without `COLORTERM` | Fullscreen | C256 | Unicode | Block |
| Linux console, `TERM=xterm` | Fullscreen | C16 | Unicode | Block |
| `NO_COLOR=1` | Fullscreen | None | Unicode | Block, no color |
| `LANG=C` or `ANYR_ASCII=1` | Fullscreen | By depth | ASCII | ASCII |
| Under 60 columns or 18 rows | Fullscreen, compact | By depth | By locale | One line |
| `TERM=dumb`, `ANYR_TUI=0`, under 28 columns or 8 rows | Line | None for dumb | ASCII for dumb | One line |
| Pipe, CI, `--json` | None | None | By locale | None |

The color depth rows for Apple Terminal, the Linux console and Windows Terminal are from documentation, not measured here.

### 5.5 Screens

Fixture: user `duyet`, credits $133.83, accounts `default` and `work`, five agents installed.

Home, 80 columns:

```text
    ▄▄ ▄▄▄     anyr 0.1.46
  ▄█▀▀█▄▄█▀    duyet · me@example.com
 ▀▀    ▀▀▀▀    $133.83 credits

❯ claude     Claude Code   anyrouter/auto
  opencode   OpenCode      anyrouter/auto
  pi         Pi            deepseek/deepseek-v4-flash · work
  fx         fx            anyrouter/auto
  grok       Grok Build    anyrouter/free · exacto
  pool       Poolside      not installed
  qwen       Qwen Code     not installed
  goose      Goose         not installed
  ↓ 3 more

↵ launch   m model   c configure   a account   s settings   ? keys   q quit
```

Home, 40 columns:

```text
▲ anyr · duyet · $133.83

❯ claude    anyrouter/auto
  opencode  anyrouter/auto
  pi        deepseek/deepseek-v4-fl…
  fx        anyrouter/auto
  grok      anyrouter/free
  pool      not installed
  ↓ 5 more

↵ launch  m model  ? keys  q quit
```

Home, signed out. Line 2 reads `not signed in`, line 3 reads `press l to sign in`, and the footer starts with `↵ sign in and launch   l sign in`. The agent list is the same. Credits show `…` while loading and `credits unavailable` when the lookup fails. The first frame never waits for the network.

Agent, 80 columns. The last line is the command for the focused row.

```text
‹ claude · Claude Code                           ~/.local/bin/claude

❯ model        anyrouter/auto                    default
  account      work                              set here
  args         --verbose                         set here
  yolo         off                               default
  exacto       off
  tools        off
  1M ctx       off
  haiku        anyrouter/free                    default
  sonnet       anyrouter/free                    default
  opus         anyrouter/free                    default
  fable        anyrouter/free                    default
  install      npm install -g @anthropic-ai/claude-code

↵ edit   x reset   esc back   ? keys
$ anyr config set launcher.claude.model <id>
```

Agent, 40 columns. `*` marks a value set here. The four tier rows appear for claude only.

```text
‹ claude · Claude Code

❯ model    anyrouter/auto
  account  work *
  args     --verbose *
  yolo     off
  exacto   off
  tools    off
  1M ctx   off
  ↓ 5 more

↵ edit  x reset  esc back
```

Account, 80 columns. Every key passes through `mask_api_key`. No screen prints a full `sk-ar-` key or any `rk_` token.

```text
‹ Account

  user       duyet · me@example.com
  plan       Pro
  credits    $133.83
  key        sk-ar-v1-testk…6789
  gateway    https://anyrouter.dev/api

❯ ● default  sk-ar-v1-testk…6789
  ○ work     sk-ar-v1-workk…3210

↵ switch   n add account   o log out   r refresh   d dashboard   esc back
$ anyr whoami
```

Account, 40 columns:

```text
‹ Account

  user     duyet
  plan     Pro
  credits  $133.83
  key      sk-ar-v1-testk…6789

❯ ● default  …6789
  ○ work     …3210

↵ switch  n add  o log out  ? keys
```

Login, 80 columns. The joined URL shows only when it fits on one line. Otherwise the screen shows `verification_uri` and the code on separate lines, as in the narrow frame.

```text
‹ Sign in

  1. Open this page in any browser

     https://anyrouter.dev/cli/device?code=ABCD-EFGH

  2. Check that it shows this code

     ABCD-EFGH

  Waiting for approval. Expires in 9:41.
  A browser was opened on this machine.

p paste a key instead   esc cancel
$ anyr login --device
```

Login, 40 columns:

```text
‹ Sign in

Open in any browser:
https://anyrouter.dev/cli/device

Code: ABCD-EFGH

Waiting. Expires in 9:41.

p paste a key  esc cancel
```

Settings, 80 columns:

```text
‹ Settings

  model        anyrouter/auto
  agent        last used (claude)
  auto-update  on
  channel      stable
  MCP gateway  follow workspace
❯ config file  ~/.anyrouter/config.yaml

↵ edit   x reset   e editor   o open   esc back   ? keys
$ anyr config edit
```

Settings, 40 columns:

```text
‹ Settings

  model    anyrouter/auto
  agent    last used
  update   on · stable
  MCP      follow workspace
❯ config   ~/.anyrouter/config.yaml

↵ edit  e editor  o open  ? keys
```

Line driver, for `TERM=dumb`:

```text
^ anyr 0.1.46 - duyet - $133.83 credits

  1  claude    anyrouter/auto
  2  opencode  anyrouter/auto
  3  pi        deepseek/deepseek-v4-flash - work
  4  fx        anyrouter/auto
  5  grok      anyrouter/free
  6  pool      not installed

number launch, m<n> model, c<n> configure, a account, s settings, q quit
>
```

No TTY, `anyr menu`:

```text
account  default  sk-ar-v1-testk…6789
credits  not checked, run: anyr credits
claude    installed      anyrouter/auto   anyr claude
opencode  installed      anyrouter/auto   anyr opencode
pool      not installed                   anyr agents install pool
```

### 5.6 Login, logout, account

| Flow | Launcher | Command |
|---|---|---|
| Device login | Login screen. `StartLogin` runs `auth::start_device_flow` and then the poll on a worker thread, and results come back as `Msg` on the idle tick that already refreshes credits. `auth::poll_device_token` gains a cancel check. | `anyr login`, `anyr login --device` |
| Paste a key | `p` on Login. Hidden input, validated with `http::validate_key`. | `anyr login --paste`, `echo $KEY | anyr login --key -` |
| Save | `persist_login` (`src/cmd/login.rs:15`) splits into `save_login(...) -> Saved` with no printing, and a wrapper that prints. Both drivers call `save_login`. | Same code |
| Add an account | `n` on Account, name checked with `valid_account_name` | `anyr account add` |
| Switch account | `Enter` on an account row | `anyr account use <name>` |
| Log out | `o` on Account, then confirm | `anyr logout [--profile P]` |
| Who and how much | Account screen, built from `StatusView` (`src/cmd/status.rs:72`) and `CreditsCache` (`src/cmd/dispatch.rs:821`) | `anyr whoami [--json]`, `anyr credits [--json]` |

Two fixes to the commands:

| Command | Today | After |
|---|---|---|
| `anyr logout` with no config file or no key | exit 4, "not signed in" | exit 0, `Already signed out.` Running it twice gives the same file. |
| `anyr login` with no TTY and no key | exit 4, hint "run `anyr login`" | exit 4, hint names `anyr login --device` and `anyr login --key -` |

### 5.7 Every launcher action as a command

| Action | Command | State |
|---|---|---|
| Launch | `anyr <agent> [--model M] [-- args]` | Exists |
| Preview a launch | `anyr <agent> --dry-run [--json]` | Exists |
| List agents | `anyr agents list [--json]` | Exists |
| Install | `anyr agents install <agent>` | Exists |
| Agent model, args, yolo | `anyr config set launcher.<agent>.model|args|yolo` | Exists |
| Agent account | `anyr config set launcher.<agent>.account <name>`, also `account use <name> --agent <agent>` | New key, old command exists |
| Exacto, tools, 1M | `anyr config set launcher.<agent>.exacto|tools|context_1m on|off` | New |
| Claude tiers | `anyr config set launcher.claude.<tier>` | Exists |
| Default model, default agent | `anyr models use <id>`, `anyr config set launcher.agent <agent>` | Exists |
| Updates, MCP | `anyr config set update.auto|update.channel|launcher.mcp_auto` | Exists |
| Log in, log out, switch, add | Section 5.6 | Exists, two fixes |
| Account and credits | `anyr whoami`, `anyr credits` | Exists |
| Config path, edit, open | `anyr config path|edit|open` | `edit` and `open` are new |

New flags and verbs also go into `src/registry.rs` (`subcommands`, `SPECS`), `src/cmd/dispatch.rs` (`allowed_flags`), `src/completion.rs` and `assets/help/config.txt`.

## 6. Subtract first

| # | Delete | Where | Why it is safe |
|---|---|---|---|
| S1 | Codex | Section 4 | Requested |
| S2 | Inline HUD | `src/cmd/menu.rs:290`, `:357-380`, `:458-520` | Line driver covers `ANYR_TUI=0` |
| S3 | Non-native launcher copy | `src/cmd/menu.rs:171-288`; `src/cmd/dispatch.rs:24-61`, `:92-121`, `:144-155` | Model and line driver build without `native` |
| S4 | Palette state, view, mouse hits | `src/tui/state.rs:337-600`; `src/tui/view.rs:384-522`, `:653-834`, `:925-968`; `src/tui/live.rs:203-268`; `Surface::Palette` and `Surface::Launcher` in `src/tui/keys.rs` | Replaced by `src/launcher` |
| S5 | String action router and its dead branches | `src/cmd/menu.rs:399-413`, `:522-919` | `Effect` enum. `bind_agent_account` (`:841`) moves to the effect runner. |
| S6 | The tabbed settings TUI, its `MAPPING` rows, the legacy config menu | `src/cmd/config_tui.rs:154-1215`; `SettingRow`, `SettingsOutcome`, `SettingsState` in `src/tui/state.rs:212-323`; `src/tui/view.rs:524-651`, `:762-806`, `:970-1015`; `src/tui/live.rs:282-333`; `src/cmd/dispatch.rs:157-179`; `ANYR_TUI_TAB` | Agent and Settings screens write through `settings::set`. `print_config_status` (`:37`) and `run_config` (`:1217`) stay. The only outside callers are in `src/cmd/menu.rs:722` and `:733`, both deleted in S5. |
| S7 | `MenuState`, `render_menu`, `run_menu_live`, `run_menu_select` | `src/tui/state.rs:134-195`, `src/tui/view.rs:331-382`, `:897-921`, `src/tui/live.rs:155-201`, `src/tui/mod.rs:81-135` | Their only caller is the legacy config menu in S6. Check with `rg` before deleting. |
| S8 | Image logo path | `src/term.rs:189-380`, `:420-430`, the PNG, Sixel and graphics tests from `:1253` to `:1420`; `assets/mark.png`, `assets/mark.sixel`; `ANYR_GRAPHICS` | `print_brand_header` has no caller |
| S9 | The nine agent tables | P4 | Replaced by `AGENTS` |

Stays: `PickerState` and the model table picker, `term::pick_inline` (used by `src/cmd/status.rs:435`), the `whoami` action menu (`src/cmd/status.rs:402-495`), `term::pick_checkboxes` (relay).

Gone from the TUI and still reachable: env mapping rows (file, `config edit`), type-to-filter on Home (11 rows fit), mouse clicks (keyboard only, text stays selectable), the key tail on every Home row (Account and Agent screens show it).

Size. A release build of the base on this host is 3,584,840 bytes stripped: one build, rustc 1.98.1, `x86_64-unknown-linux-gnu`. The budget is 3,579,931. CI may use a newer stable, so treat this as "no headroom", not as a failing gate. Measure the base and each commit with one toolchain and compare the difference. The deletions above are larger than the additions by estimate, not by measurement.

## 7. Test plan

Frames are golden text files under `src/launcher/frames/`, one per screen, width and glyph set, compared by one helper and rewritten with `ANYR_BLESS=1`. The mockups in 5.5 are their first content.

| Feature | Test | Fails when |
|---|---|---|
| Agent table | Unit, `src/agents.rs`: ids and aliases are unique; each id is dispatchable, has a help page, a completion entry, an MCP strategy and a row in `commands --json`; every id named in `portable.rs` and `spawn.rs` hooks is in the table | A row is added without wiring, or an id is misspelled |
| Agent table, no behavior change | `anyr commands --json`, `anyr --help`, `anyr <id> --dry-run --json` for all ids, saved before commit 1 and compared after | The refactor changes output |
| Launch for every agent | `tests/more_launchers.rs`: loop over `AGENTS`, point `path_env` at `tests/fake-agent.py`, assert the fake saw the key in `wire.auth_env` and the base URL in `wire.base_url_env`. Existing `launcher_passthrough`, `opencode_launcher`, `launch_json_dry_run`, `launch_scripted`, `grok` stay green. | A launch sends the wrong variable, or the plumbing regresses |
| Codex removed | `tests/cli.rs`: `anyr codex` exits 2 and names the agents; `agents list --json` has no codex; no shipped help page, completion script or `commands --json` contains "codex" | Codex is reachable or advertised again |
| Codex keys tolerated | `tests/launcher_settings.rs`: a file with `last_tool`, `default_tool`, `agents.codex`, `tools.codex` (one full block, one with only `command`). `config get --json` and `menu` exit 0, and after `config set update.auto false` the four keys still hold their values. | A read crashes or a write drops what the TS CLI needs |
| State machine | Unit, `src/launcher/mod.rs`: one case per row of the transition table, asserting the next `Screen` and the `Effect`. Signed-out Enter sets `resume`, and `DeviceDone(Ok)` then returns `Launch`. Every `KEYS` hint has a handler that returns something other than "ignored". | A key does the wrong thing, or a hint names a dead key |
| Frames | Unit, `src/launcher/view.rs`: each screen at 28, 40, 60, 80, 120 columns, Unicode and ASCII, signed in and out, against the golden file. Every line is at most the width. ASCII frames have no byte above 0x7F. | Layout, wording, truncation or the fallback breaks |
| Logo | Same goldens: block mark at 80x24, one-line mark at 40x16, ASCII mark under `ANYR_ASCII=1`. Replaces the "no logo" assert at `src/tui/view.rs:1118`. | The logo is missing or shown where it does not fit |
| Ratatui render | Unit, `src/launcher/live.rs` with `TestBackend` at 40x16, 80x24, 120x40: buffer text equals `view`; with `None` every cell has `Color::Reset` foreground and background; with `C16` no cell is `Rgb` or `Indexed`; with `C256` no cell is `Rgb`; the cursor row is bold in all four | A color leaks into a mode that cannot show it |
| `Caps::detect` | Unit, `src/term.rs`: one case per row of the terminal table | A terminal gets the wrong driver, depth or glyphs |
| Scrolling | Unit: 11 agents in 16 rows shows `↓ n more`, and moving down brings the last row into view | Rows are cut with no mark |
| Secrets | Unit: with a full key in the config, no frame of any screen or width contains the key or an `rk_` token. `tests/tty_render.rs`: the same for the raw PTY bytes of a whole login session. | A key reaches the screen |
| Real terminal | `tests/tty_render.rs`, each shell, widths 40, 80, 200: Home starts on row 0 with the right logo. `NO_COLOR`: no color SGR. `TERM=dumb`: no escape byte and a typed prompt. Piped: help, no escapes. Key walk `a`, `esc`, `s`, `esc`, `c` shows email, `$133.83`, the masked key, the config path and the model row. | The real binary draws something else than the unit frames |
| Launch from Home | `tests/tty_render.rs:506`, kept: Enter runs the fake agent and the screen ends with `anyr claude` | Launch or the printed command breaks |
| First frame is offline | `tests/tty_render.rs`: the server holds `/v1/me` for 300 ms. The screen first shows `…` for credits, later `$133.83`. | The launcher waits for the network before drawing |
| Device login, command | `tests/cli.rs` with `serve_routes`: start, one pending poll, token, key check. `anyr login --device` off a TTY exits 0, stderr has the URL and code, `config.yaml` holds the key with mode 0600, output has the masked key only. Denied and expired exit non-zero and save nothing. | Device login stops working or leaks the key |
| Device login, launcher | `tests/tty_render.rs`: signed out, Enter on claude. Screen shows `ABCD-EFGH`, then the fake agent runs. `esc` during the wait returns to Home and the server sees no further poll. | In-launcher login, resume or cancel breaks |
| Paste login | `tests/tty_render.rs`: `l`, `p`, type the key, Enter. Signed in, and the key never appears on screen. | Paste fails or echoes |
| Logout | `tests/cli.rs`: twice in a row exits 0 both times with the same file; no config file exits 0; the `work` key is untouched. `tests/tty_render.rs`: `a`, `o`, `y`, then Home says `not signed in` and the file has no `api_key` for `default`. | Logout is not idempotent or clears the wrong account |
| Login hint | `tests/cli.rs`: `anyr login </dev/null` exits 4 and the hint contains `--device` and `--key -` | The circular hint returns |
| Account and credits | `tests/tty_render.rs` walk above. Existing `tests/status.rs` and `tests/credits.rs` stay green. | The account view or the commands regress |
| Config path | `tests/cli.rs`: `config path` off a TTY prints the path under `ANYROUTER_HOME` | The path is wrong or needs a TTY |
| Config edit | Unit: `editor_command(env, os)` for `VISUAL` over `EDITOR` over the default, with arguments split. `tests/tty_render.rs`: two fake editors that each append a different marker; with both set the `VISUAL` marker is in the file. Off a TTY: exit 2 and the path in the hint. A missing file is created with mode 0600. Settings `e` runs the fake editor and the changed model shows on return. | Wrong editor, wrong precedence, or the launcher shows stale values |
| Config open | `tests/cli.rs`: fake `xdg-open` and `open` first on `PATH` record their argument, which must be the config path. With no opener: exit 0 and the path printed. | Open targets the wrong file or fails without a fallback |
| Settings parity | `tests/launcher_settings.rs`: for each new key, `config set` then `--dry-run --json` shows the routing body or account. Unit: each Agent row's `Effect::Set` carries the `Setting` that its command line names. | A launcher row and its command write different things |
| Short config file | Unit, `src/config.rs`: default config serializes with no `tools:` block; a changed `command` writes only that key; parse then serialize is stable; a file written by 0.1.45 parses to the same `Config` | Defaults are written again or an override is lost |
| wasm | CI `wasm` job: `cargo build --release --target wasm32-unknown-unknown --no-default-features` | The model or line driver pulls in a native dependency |
| Size and speed | `python scripts/bench.py measure …` from `AGENTS.md`: size within budget, each timed command at 5 ms median or less | The redesign grows the binary or slows startup |

## 8. Commit order

Each commit passes `cargo fmt --check`, `cargo clippy --locked --all-targets`, `cargo test --locked --all-targets` and the wasm build. Commits 1, 2, 8 and 10 also record the release size.

| # | Commit | Contains | Check |
|---|---|---|---|
| 1 | `refactor(agents): describe every agent in one table` | `src/agents.rs` with 12 rows, codex included. All readers in 5.1 move to it and the old tables go. | Output comparison from section 7 is identical. Size does not grow. |
| 2 | `feat(agents)!: stop launching codex` | Section 4. The `mcp add codex` removal is a separate hunk (D1). | Codex tests. `rg -i codex src assets README.md` shows only the removal message and the config tests. |
| 3 | `fix(auth): make logout repeatable and the login hint usable` | Section 5.6, the two fixes | Logout and login hint tests |
| 4 | `feat(config): add config edit and config open` | Section 5.3 commands, help, completion, registry | Config edit, open and path tests |
| 5 | `feat(config): set agent account and routing with config set` | Four new `Setting` variants | Settings parity test, command half |
| 6 | `refactor(config): write only the tool settings that differ` | `serialize_config` | Short config file test. Can be dropped without touching the rest. |
| 7 | `feat(term): detect color depth and ASCII terminals` | `Caps`, `Glyphs`, `Palette`. Deletes S8. | `Caps::detect` test. Existing `NO_COLOR` and dumb tests stay green. |
| 8 | `feat(launcher): one launcher model with home, agent, account and settings screens` | `src/launcher/mod.rs`, `view.rs`, `line.rs`, `live.rs`, golden frames. `menu.rs` becomes the effect runner. Deletes S2 to S7. Login still leaves the screen and runs `run_login`, as it does today. | State machine, frames, logo, render, scrolling, secrets and PTY tests |
| 9 | `feat(launcher): sign in and out without leaving the launcher` | Login screen, cancel check in the poll, `save_login` split, paste, add account, log out | Device, paste and logout PTY tests |
| 10 | `docs(launcher): describe the new launcher` | README launcher section, `assets/help/*`, `.agents/skills/verify-anyr` text and regenerated artifacts | `anyr help` tests. Size and timing recorded in the PR. |

## 9. Owner decisions

| # | Question | Default in this spec |
|---|---|---|
| D1 | Does `anyr mcp add codex` go too? | Yes. It is a separate hunk in commit 2. |
| D2 | The `whoami` action menu repeats the Account screen. Remove it? | No. Not part of the launcher. |
| D3 | Home loses type-to-filter and mouse clicks. | Accepted for a shorter screen and selectable text. |
| D4 | Commit 6 changes what anyr writes to the shared file, never what it reads. | Included, last to merge if in doubt. |
