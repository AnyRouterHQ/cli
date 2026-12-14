# CLI design A: gap against the Rust CLI

Goal (owner, 2026-12-10): ship design A, the one-screen launcher, to users who install the Rust CLI.
Source: artifact https://claude.ai/artifact/LKfYviuZT6guhraHZ5dVbb (`Main.dc.html`). Reference implementation: `packages/cli` in the
monorepo (home card feee84bb0, noun-verb registry 0da1c2c96, exit codes and envelope f93bdd3b3, launch 1a916d51d,
config v2 agents 9c6f527ac, keyless profile 8470e85ac). Port behavior, not code. Base: `origin/main` at 0.1.51 (439d40a).

Legend: **done** = same behavior shipped. **different** = same job, other shape; the note says what differs.
**missing** = nothing yet. Files are in this crate.

## Codex: which decision is newer

- `plans/launcher-redesign.md` and the removal of codex: commit c0361af, 2026-12-02 (agent removal 2f951f8).
- Design A and its reference commits (dd92d36e1 keeps `codex.mjs` as an adapter): 2026-12-10.

Design A is the newer decision, so codex is back in scope. This PR does **not** restore it: `git revert 2f951f8` conflicts in 9 files
(`src/cmd/menu.rs`, `src/cmd/portable.rs`, `README.md`, three tests, three skill docs) after eight days of change, and codex needs its
launch args, MCP wiring and portable flag cells back. It is phase 2 (below). Every home row comes from `src/agents.rs`, so a restored
codex appears on the card with no card change.

## The gap, element by element

| # | Element of A | State | Where, and what differs |
| --- | --- | --- | --- |
| 1 | Home card, `anyr` with no args | different | `src/launcher/view.rs:745` `home`, `src/cmd/menu.rs:run_launcher`. One screen, agent rows, keys `↵ m c a s ? q`, signed-out `l`. A prints once on the main screen and waits for one key; Rust draws a full-screen frame (`src/launcher/live.rs`, alternate screen) with a logo header, five widths and an ASCII set. Not rebuilt: that is the launcher P1 complaint ("four launchers") in reverse. |
| 1a | Header: account, plan, masked key, "in keychain" | different | Header rows: `anyr`, `account`, `credits · plan` (`header.rs`). The masked key is on the account screen, not the card. |
| 1b | Credits, Today, Default model line | done (phase 2: today on the credits line) | Credits in the header, default model as the `model` shortcut row. **Today** (spend) is missing: it needs a usage call on the first frame, and the first frame must not wait for the network. |
| 1c | AGENT, MODEL, EFFORT, STATE columns | different | Rows show agent, name, model. Effort now shows as `· effort xhigh` once saved (this PR). STATE is a divider: installed agents first, the rest behind `+ show not installed (N)` (A lists them with "not installed"). |
| 1d | Editors line (cursor, cline, windsurf: a config to paste) | done (phase 2: a muted line under the shortcuts, wide layout) | No editor agents in `src/agents.rs`. Phase 2. |
| 1e | Number keys 1-5 select | different | Arrow keys and `j k`; a typed line (`TERM=dumb`) numbers rows. |
| 1f | Skip line: `anyr claude` launches now, `anyr status --json` | done | `anyr <agent>` launches; `status` is an alias of `whoami`, JSON on `--json`. Not printed on the card. |
| 2 | Launch plus pick a model (`anyr claude -m`) | done | `-m`/`--model` and the picker (`src/cmd/model_picker.rs`, `anyr models --pick`), `m` on the card. `models use <id> --agent <a>` saves one agent's model (`src/cmd/models.rs`). |
| 3 | Switch model mid-session, way 1: `/model` inside Claude Code | unverified | Depends on gateway model discovery being on in the child env; not checked here. |
| 3b | Way 2: `anyr model use <id> --session <id>` | missing | Needs a gateway session alias (`new: gateway session alias` in A). Server work first. Phase 2. |
| 3c | Way 3: relaunch and resume, `anyr claude -m <id> -- --resume` | done | Everything after `--` goes to the agent (`parsed.passthrough`, `src/cmd/launch.rs`). |
| 4 | `anyr agent show` / `agent set` | done (this PR) | Singular noun `agent` for `agents`, `show` for `get`, `set <id> model\|effort\|slots.TIER <value>`, empty clears (`src/cmd/agents.rs`). Saved effort is what a launch uses without `--effort` (`src/cmd/launch.rs`). Works with no config and no key. |
| 4b | Agent show: SETTING / VALUE / FROM table | different | `agents get` prints one row (id, installed, model, effort, profile, key_source, path). No per-setting FROM column. |
| 4c | `--project`: write `anyrouter.yaml` | missing | Rust has no project file. Phase 2, with the schema. |
| 4d | `anyr config edit` (validated on save) | done | `src/cmd/config_file.rs`; needs a terminal and says where the file is without one. |
| 4e | Config v2 `agents:` map shared with the TypeScript CLI | different | Rust reads and writes `agents.<id>.default_model`, `profile`, `args`, `effort` (new, same name). JS v2 writes `model` and `slots`. Rust keeps unread keys (`AgentBinding.extra`), but the two spellings of model do not meet. Owner call; AGENTS.md forbids renaming Rust fields. Slots live on the profile (`claude_haiku`), not under the agent. |
| 5 | Account screen: plan, credits split, today, lifetime, keys, `t k u s o` | different | Account screen `src/launcher/view.rs:1098`, `anyr account`, `credits`, `usage`, `keys`, `logout`. No monthly-plus-top-up split or lifetime line. `t` (top up) and `k` hotkeys missing. |
| 6 | First run: browser, device-code fallback, no wizard | done | `src/cmd/login.rs`, `src/auth.rs`: browser, then `--device`, `--key -`; signed-out card says `press l to sign in`. |
| 6b | First run summary: "Found N agents", default model and agent | partly done (phase 2) | First sign-in prints `Found  N agents  a, b`. Default model and agent are not in it. |
| 6c | Key in the OS keychain | different | Key is in `config.yaml` (mode 0600) by design; AGENTS.md pins the file. |
| 7 | Errors: 402 / 403 / 429 cards before the agent starts | done (phase 2) | Launch has no gateway probe; the agent meets the error. Needs a preflight call. Phase 2. |
| 8 | `--json` error envelope | done (phase 2) | Errors on **stderr**: `{"error":{"code","exit","message","hint","retryable","request_id"}}` (`src/exit.rs` `json_line`). A puts `{ok:false,error}` on **stdout**, and `{ok:true,data}` on success. Rust prints bare data on success. Wrapping every success is a breaking change for every script; owner call. |
| 9 | Exit codes | done (phase 2) | See the table below. Not renumbered here. |
| 10 | `--no-input` | done (this PR) | `src/term.rs`, `src/commands.rs`, `ANYR_NO_INPUT=1`. |
| 10b | No colour or spinner off a TTY; `--dry-run` redacted | done | `NO_COLOR`, TTY checks in `src/term.rs`; `--dry-run` and `--json --dry-run` (`tests/launch_json_dry_run.rs`). |
| 11 | Noun-verb grammar, `anyr <noun> <verb>` | different | Plural nouns (`models`, `agents`, `keys`, `account`) with singular aliases for `model` and now `agent`. `anyr commands --json` lists them (`src/registry.rs`). |

## Exit codes: why they are not renumbered

Rust already publishes a table (README, `docs/agents.md`, `anyr commands --json`, 28 `exit::` call sites and the live e2e tests in `src`). Every number from 3 to 8 means
something else in A. Moving them breaks every script written against 0.1.x, so it needs an owner decision, as a `feat!`.

| A | name in A | Rust today | note |
| --- | --- | --- | --- |
| 0 | ok | 0 ok | same |
| 1 | failed | 1 error | same |
| 2 | bad usage, or `--no-input` needed a value | 2 usage, 6 confirm_required | two Rust codes fold into 2 |
| 3 | not signed in | 4 auth (also 403 scope), 3 not_found | A has no not_found |
| 4 | out of credits (402) | 8 payment_required | |
| 5 | model needs your key (403) | 4 auth | Rust cannot tell a BYOK 403 from a rejected key |
| 6 | rate limited (429) | 5 rate_limited | |
| 7 | agent not installed | 1 error | no code today |
| 8 | gateway unreachable | 7 network | |
| 130 | interrupted | 130 (signal) | same |

Proposed phase 2, if the owner wants A's numbers: renumber `CODES` in `src/exit.rs`, add `agent_not_installed`, split the 403 into
`auth` and `byok_required` by the gateway error code (as `httpError` does in `result.mjs`), update README, `docs/agents.md`, the
`help agents` page and about 12 test sites. Either way, `retryable` stays.

## What this PR ships

1. `anyr agent show|set`: `set <id> model|effort|slots.TIER <value>`, saved effort used at launch, effort on the home row.
2. `--no-input` and `ANYR_NO_INPUT=1`.
3. This file, with captures of the home card.

## Phase 2 checklist

- [x] Exit codes renumbered to A's table (owner pick: design A wins). not_found stays an error kind that exits 1 (code `not_found`), confirm_required exits 2 (code `confirm_required`); `src/exit.rs` `number()` maps the kind at the boundary. A 403 is `byok_required` (5) only when the gateway names a non-key error code, else not_signed_in (3).
- [x] `{ok,data}` success envelope and `{ok:false,error}` on stdout (text on stderr). `exit::print_data` / `cmd::view::print_json` are the one print path. Not wrapped, by design: `api` (server body), `schema`, `commands`, `help`, `eval` (own documents). `tests/json_contract.rs` walks every command and fails a bare answer.
- [x] Restore codex (2f951f8 reverted by hand: conflicts were test-only; display order claude, codex, opencode, pi, fx, grok, ...).
- [x] Preflight on launch (`src/preflight.rs`): one chat probe, run beside the catalog and MCP lookups, for a concrete non-preset model on a real launch. 402 (4), 403 BYOK (5) and 429 (6) stop before the agent starts, with `hint`, `url`, `status` and `retry_after_s` in the JSON error. Anything inconclusive launches. `ANYR_NO_PREFLIGHT=1` or `ANYR_NO_CATALOG=1` skips it. Not built: the interactive 429 retry loop (r / m / q) and the `alternatives` list.
- [ ] `anyr model use <id> --session <id>` (needs the gateway session alias).
- [ ] `agent show` with a FROM column per setting; `--project` and an `anyrouter.yaml` schema.
- [x] Card: today spend (`today_cost` from the `/v1/credits` call the launcher already makes, now always asked; the first frame still does not wait) and the editors line. Not built: the masked key on the card.
- [x] First-run summary after login: agents found, then `Default  <agent> on <model>` (first sign-in only).
- [ ] Decide the config spelling shared with the TypeScript CLI (`model` or `default_model`, `slots`).
- [ ] Account screen: monthly and top-up split, lifetime, `t` top up, `k` new key.

## Home card pass 3 (owner screenshot, 0.1.53)

- [x] Gap under the logo: the idle page reserved three blank rows for a notice; it keeps one. A notice takes its own row and the blank below it, so the list moves by that when one shows.
- [x] Account said twice: the `account` shortcut row says `switch · keys · sign out` while the header names the account (from 40 columns).
- [x] `fx  fx`: a name equal to its id is not printed twice.
- [x] Editors note is a row of the shortcuts block (`editors  cursor · cline · windsurf   anyr cursor`), not a sentence under it.
- Not done, with the reason: session alias (server), `--project` file and FROM column (schema), config spelling (owner call), account split and `t`/`k` (needs the credits split from the server), masked key on the card.

## Captures

Home card, 120x30, fake gateway on a local port, fake key, `claude` with a saved effort (tmux `capture-pane`):

```
     ▄▄▀█████▄
    ▄███    ▀█     anyr     0.1.51 · stable
   ██  ▀█▄▄▄█▀     account  default · you@example.com · laptop
 ▄█▀    ▀█▄██      credits  $12.40 · Go
▄█▀      ▀█▄▀█▄



❯ claude     Claude Code   anthropic/claude-sonnet-4-6 · effort high
  opencode   OpenCode      moonshotai/kimi-k2.5
  pi         Pi            anthropic/claude-sonnet-4-6
  + show not installed (8)
  ── shortcuts
  account    default · you@example.com
  model      anthropic/claude-sonnet-4-6  shared default
  settings   ~/.anyrouter/config.yaml













↵ launch   m model   c configure   a account   s settings   ? keys   q quit
```

Agent settings and a failure for an agent (`--no-input --json`, empty home):

```
$ anyr agent set claude slots.haiku z-ai/glm-4.7-flash
claude   installed  effort high  key_source profile  path /tmp/anyr/bin/claude
exit 0
$ anyr agent set claude effort xhigh
claude   installed  effort xhigh  key_source profile  path /tmp/anyr/bin/claude
$ anyr agent show claude --json
{
  "args": [],
  "effort": "xhigh",
  "id": "claude",
  "installed": true,
  "key_source": "profile",
  "last": false,
  "model": null,
  "name": "Claude Code",
  "path": "/tmp/anyr/bin/claude",
  "profile": null,
  "version": null
}

$ anyr agent set claude effort turbo
error: Invalid launcher.claude.effort "turbo". Expected one of: minimal, low, medium, high, xhigh, max.
exit 2
$ ANYROUTER_HOME=empty anyr claude --no-input --json
{"error":{"code":"auth","exit":4,"hint":"run `anyr login --device`, pipe a key with `anyr login --key -`, or set ANYROUTER_API_KEY","message":"not signed in, and there is no terminal to ask for a key","retryable":false}}
exit 4
```
