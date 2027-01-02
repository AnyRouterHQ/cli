# anyr

Point any coding agent at AnyRouter. One key, every provider.

```bash
curl -fsSL https://anyrouter.dev/cli.sh | bash
```

`anyr` is the command line for [AnyRouter](https://anyrouter.dev/?utm_source=github&utm_medium=readme&utm_campaign=cli). It is one
native binary, so there is no runtime to install. It signs you in, then starts
Claude Code, Codex, Grok Build, OpenCode and other coding agents with your key
and model already wired to the gateway. It also chats with models, manages keys
and presets, publishes pages, and serves your local models. This line is
**0.1.x**.

[![CI](https://github.com/AnyRouterHQ/cli/actions/workflows/ci.yml/badge.svg)](https://github.com/AnyRouterHQ/cli/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/AnyRouterHQ/cli/branch/main/graph/badge.svg)](https://codecov.io/gh/AnyRouterHQ/cli)

## Features

- **Launchers**: `anyr claude`, `anyr codex` and ten more start a coding agent through the gateway. The key reaches the agent through its environment, never argv or a file ([Launchers](#launchers)).
- **Chat and models**: `anyr chat` asks a model from the terminal, a pipe or a REPL. `anyr models` browses the catalog and sets your default.
- **Scripts first**: `--json` works wherever a command has a JSON form, answers are `{"ok":true,"data":…}` and errors `{"ok":false,"error":…}` on stdout, and exit codes are fixed. Without a TTY there are no prompts, spinners or update notices ([For agents and scripts](#for-agents-and-scripts)).
- **Keys, presets and logs**: scoped keys for CI with a spend cap, saved routing presets, request logs and the credit ledger.
- **Publish**: `anyr artifact publish` turns a file or folder into a shareable URL.
- **Relay and pool**: `anyr relay` serves your local models through AnyRouter, and `anyr pool` shows the shared pool.
- **Plain terminal output**: text from the top left and thin lines. Color is off when stdout is not a terminal or `NO_COLOR=1` is set.

## Install

```bash
curl -fsSL https://anyrouter.dev/cli.sh | bash
```

The installer downloads `anyr-<os>-<arch>` from
[GitHub Releases](https://github.com/AnyRouterHQ/cli/releases) into
`~/.local/bin`. Add that directory to `PATH` if the installer says so. CI builds
linux x86_64/arm64 (glibc and static musl), macOS x86_64/arm64, Windows x86_64
and wasm32. On Alpine, on other musl systems and on glibc older than 2.39 the
installer picks the static `anyr-<os>-<arch>-musl` build, and `anyr update`
keeps a musl install on musl. `ANYR_LIBC=musl` or `ANYR_LIBC=gnu` overrides the
choice.

On Windows, in PowerShell 5.1 or later (no admin rights needed):

```powershell
irm https://raw.githubusercontent.com/AnyRouterHQ/cli/main/install.ps1 | iex
```

It installs `anyr.exe` into `%LOCALAPPDATA%\Programs\anyr` (`ANYR_BIN_DIR`
overrides), checks it against the release's `checksums.txt` and adds that
directory to your user `PATH`. `ANYR_CHANNEL=beta` or `ANYR_VERSION=<x.y.z>`
pick another build. Windows on arm64 gets the x64 build, which runs under
emulation.

Every release asset and its `checksums.txt` carry a GitHub build provenance
attestation. To check that a file was built by this repo's CI:

```bash
gh attestation verify anyr-linux-x86_64 -R AnyRouterHQ/cli
```

The same script is served from this repo, and `--channel beta` installs the
prerelease that every push to `main` publishes:

```bash
curl -fsSL https://raw.githubusercontent.com/AnyRouterHQ/cli/main/setup.sh | bash
curl -fsSL https://raw.githubusercontent.com/AnyRouterHQ/cli/main/setup.sh | bash -s -- --channel beta
```

Use `setup.sh` instead of a hand-built `releases/latest/download/...` URL. When
the latest non-prerelease has no assets (v0.1.11 shipped empty) that URL 404s,
and `setup.sh` falls back to a release that has `anyr-linux-x86_64`. Direct tag
URLs look like
`https://github.com/AnyRouterHQ/cli/releases/download/<tag>/anyr-linux-x86_64`.
More at [anyrouter.dev/cli](https://anyrouter.dev/cli?utm_source=github&utm_medium=readme&utm_campaign=cli).

### npm / npx

npm `@anyr/cli@latest` is still the previous JS CLI. The native line stays
**0.1.x** and publishes with `--tag next` until a human retags.

```bash
npx @anyr/cli@next --help
npx @anyr/cli@next login
npm install -g @anyr/cli@next
```

The npm package is a thin Node wrapper. It execs a shipped binary in
`binaries/` when present, otherwise it downloads the matching GitHub Release
asset (`anyr-linux-x86_64`, `anyr-linux-arm64`, `anyr-darwin-x86_64`, `anyr-darwin-arm64`, `anyr-windows-x86_64.exe`).

### Upgrade

```bash
anyr update                 # install latest for your current channel
anyr update --beta          # switch to beta (prereleases) and update
anyr update --stable        # switch to stable and update

anyr upgrade --check
anyr upgrade --check --channel beta   # one-shot, does not persist
```

You can also re-run the installer or bump the npm `next` tag. Auto-update
follows `update.auto` and `update.channel` in `anyr config`, and `--quiet` or
`ANYR_QUIET=1` turns off update notices and the background update.

## Quick start

Sign in once. The key is saved on this machine.

```bash
anyr login            # browser, device code or paste
anyr login --device   # headless / SSH
```

Then launch an agent through the gateway:

```bash
anyr claude           # asks before it logs in or installs anything
anyr claude --ok      # same, skipping the confirmation prompts
anyr codex --ok       # also: grok, opencode, pi, pool, qwen, goose, aider, crush, kilo, fx
```

With no command on a terminal, `anyr` opens the launcher: pick an agent and press
Enter ([Launcher](#launcher)). To send one request without an agent, use
`anyr chat`. Add `--json` when a script reads the result:

```bash
anyr chat "Reply with ok"
git diff | anyr chat "Review this" -
anyr chat "Reply with ok" --json
```

Run `anyr chat` with no prompt on a terminal for an interactive session. Type
`/help` for the session commands: `/model`, `/models`, `/reasoning`, `/login`,
`/logout`, `/whoami`, `/clear`, `/system`, `/usage`, `/save`, `/copy`, `/footer`
and `/exit`. A thinking model's reasoning streams into a dim box above the answer,
and the stats line under each answer reports reasoning tokens and cost;
`--footer persistent` keeps those lines in your scrollback instead of erasing
them.

The prompt supports the usual line editing (`Alt`/`Ctrl`+`←`/`→` by word,
`Alt`/`Ctrl`+`Backspace` and `Ctrl-W` delete a word, `Ctrl-A`/`E` jump to the
start/end, `Ctrl-U`/`K` delete to the start/end), and `Up`/`Down` recall
earlier prompts. `Ctrl-C` clears the line; twice on an empty line it exits.

On a terminal (or with `--yolo`) the model can also use tools: `bash`,
`read_file`, `write_file`, `edit_file` and `list_dir`. The read-only ones run at
once; the others ask `[y/N/always/skip]` first. `--no-tools` keeps plain chat
and `--max-turns <n>` caps the rounds one prompt may take (default 25).

More first steps:

```bash
anyr --help                 # the everyday commands; anyr help --all for every command
anyr usage                  # credit balance
anyr models use <id>        # persist default model
anyr keys audit             # keys that look unused, with the reason
anyr account use work       # switch saved profiles
anyr claude --install --ok  # install Claude Code first if missing
anyr onboard impl           # paste-ready prompt for a coding agent
anyr plan                   # migration plan prompt (no code changes)
anyr fix                    # repair LLM wiring through AnyRouter
anyr decision --model typesafe/jev \
  --state 'Help! My payouts have been failing for 3 days.' \
  --questions '{"is_urgent":{"type":"noul","instructions":"Does this convey urgency?"}}'
```

## Commands

`anyr help --all` prints the full map, and `anyr <command> --help` the detail
for one command.

| Group | Commands |
|-------|----------|
| Sign in | `login`, `logout`, `whoami`, `account`, `auth` |
| Chat and models | `chat`, `models`, `embed`, `extract`, `eval`, `task`, `delegate`, `decision`, `prompt` |
| Launch | `claude`, `opencode`, `pi`, `fx`, `grok`, `pool`, and more ([Launchers](#launchers)); `agents`, `t3`, `acp` |
| Relay | `relay` |
| Publish | `publish`, `apps`, `artifact` |
| Account | `api`, `credits`, `stats`, `usage`, `logs`, `generation`, `presets`, `mcp`, `transactions`, `keys`, `byok` |
| Setup and help | `config`, `menu`, `onboard`, `upgrade`, `completion`, `commands`, `help` |

### For agents and scripts

`--json` (or `ANYR_OUTPUT=json`) works on every command: JSON on stdout where
the command has a JSON form, and every error as `{"ok":false,"error":…}` on stdout (text on stderr). `api`, `schema`, `commands`, `help` and `eval` print their own documents.
Without a TTY there are no prompts, spinners or update notices.

```bash
anyr commands --json                     # the whole command tree
anyr chat "Reply with ok" --json         # {"id","model","content","finish_reason","usage"}
git diff | anyr chat "Review this" - --no-stream
anyr help agents                         # the guide, from docs/agents.md
```

Exit codes: 0 ok, 1 error (a missing id is code not_found), 2 usage or needs --yes,
3 not signed in, 4 out of credits, 5 model needs your key, 6 rate limited,
7 agent not installed, 8 gateway unreachable.

### Launch without a terminal

Every launcher action is also a command, so a script or an agent can do what
the launcher does ([Launcher](#launcher)). This is the walk `tests/launcher_noninteractive.rs` runs:

```bash
printf '%s\n' "$ANYROUTER_KEY" | anyr login --key-stdin   # the key never goes in argv
anyr agents set claude --model z-ai/glm-4.7 --profile default
anyr claude --dry-run --json      # the plan: model, masked key, argv, redacted env
anyr agents list --json           # one row per agent
anyr claude                       # agent missing: exit 7, names `anyr claude --install`
anyr                              # no TTY: prints help, exit 0, never prompts
```

On a terminal, the launcher prints the same command when you leave it (for
example `anyr claude`).

`anyr agents` reads and writes the same `agents.<id>.*` fields as
`anyr config set launcher.<agent>.*` and `anyr keys set --agent`:

| Command | What it does |
|---------|--------------|
| `agents list [--json]` | Each agent: `installed`, `path`, `version` (when a launch already probed it), bound `model` and `profile`, `key_source` (`agent`, `profile`, `env` or `none`), `args`, `last`. No network; never a key |
| `agents get <agent> [--json]` | One row |
| `agents set <agent> [--model M] [--profile P] [--key-stdin] [--args="..."]` | Binds them. The same values again change nothing, not even the file's bytes |
| `agents unset <agent> [--model] [--profile] [--key] [--args] [--all]` | Clears them |
| `agents install <agent> [--yes]` | Runs the agent's installer; off a terminal it needs `--yes` (exit 2) |

An unknown agent or account exits 1 (code `not_found`), with the valid choices as the hint.

`auth` is the whole account noun: `auth list|add|rename|remove` run the same
code as `account`, and `auth status --local [--json]` lists every saved
account from `config.yaml` without a network call (name, active, masked key,
`key_source`, `has_management_key`, `default_model`; exit 0 unless the file
cannot be read). Plain `auth status --json` keeps its fields and adds the same
`profiles` array. `--key-stdin` works on `login`, `auth login` and
`account add`.

`anyr schema [command [sub]]` lists, per path: typed `flags`, `args`, `auth`
(`none|sk|ak`), `mutating`, `idempotent`, `exits`, and `output`, a JSON
Schema for the `--json` stdout where anyr builds it, or
`"output_passthrough": true` where the JSON is the API's own body.

## Command reference

### Dashboard from the terminal: `anyr api`

```bash
anyr api me                          # profile and balance
anyr api keys list --json
anyr api keys create ci-bot          # secret on stdout only: KEY=$(anyr api keys create x)
anyr api GET /credits                # raw request, like `gh api`
anyr api PATCH /keys/<hash> disabled=true limit:=25
anyr api POST /apps/explain/submissions --data @body.json     # body from a file
cat body.json | anyr api POST /apps/explain/submissions --data - -H 'X-Trace: 1'
```

Resources: `me credits keys logs presets aliases models providers dashboard hubs connections`.
Run `anyr api --help` for verbs. Piped output is TSV; pass `--json` for JSON.
Errors exit 2 (usage), 1 (404, code `not_found`) or 3 (401/403).

### Publish to an app: `anyr publish`

Apps publish their own JSON Schema; the CLI knows no app by name. `publish` checks
your document against that schema locally (problems listed by field, exit 2, nothing
uploaded), then sends it and prints the URL.

```bash
anyr apps schema explain > schema.json        # what an agent must produce
<agent produces explain json> | anyr publish explain -
anyr publish explain fig.json --dry-run       # server checks it; nothing uploaded
anyr publish explain fig.json --visibility public --yes
anyr apps ls explain                          # what you published
anyr apps visibility explain <id> private
anyr apps rm explain <id> --yes
```

Visibility is `unlisted` by default (link works, not listed), `private` (only you) or
`public` (listed after review). Re-running the same document is safe: it carries a
stable `Idempotency-Key`, so the server returns the original instead of a copy.

### Publish a page: `anyr artifact`

```bash
anyr artifact publish report.html --title "Q3 report"   # prints the URL
anyr artifact publish ./site --visibility link          # folder upload
anyr artifact publish report.html --id <id> --label v2  # new version
anyr artifact ls                     # first page
anyr artifact ls --cursor <c>        # next page (cursor printed to stderr)
anyr artifact ls --all --json        # every page, one merged result
anyr artifact visibility <id> public --yes
anyr artifact rm <id> --yes
```

A file is sent inline; a folder uploads file by file and skips dotfiles,
`node_modules` and `.git` (limits: 200 files and 100 MB per publish, per-file by plan: 10 MB Free, 25 MB Go, 50 MB Pro, 5 MB per page or source file, 100 MB per `.mp4` or `.webm`, 5 MB for a single text file). A single `.mp4` or `.webm` publishes as a video page. `--id`
builds on the current version; if someone published first the command exits 2
and prints the current version. `public` asks for confirmation unless `--yes`.

### Scoped keys for CI: `anyr keys`

```bash
anyr keys create ci-bot --limit 25 --reset monthly --endpoints chat,embeddings --expires 30d
KEY=$(anyr keys create ci-bot --limit 5 --quiet)   # secret only on stdout, not saved
anyr keys update <hash> --limit 50 --disable       # --enable turns it back on
anyr keys show <hash>                              # limit, spent, endpoints, expiry
anyr keys rotate <last4> --yes                     # new secret, shown once; old one stops working
```

`--limit` is a USD cap, `--reset` its window (daily, weekly, monthly),
`--expires` takes `30d`, `12h`, `45m` or `2w`. `--endpoints` takes names (chat,
embeddings, moderations, rerank, documents, speech, decisions, mcp, me, relay,
models, keys, credits, logs, dashboard, trace). `chat`, `messages` and
`responses` share one grant on the server, so each covers all three.
`keys rotate` keeps the key's id, name, limits and spend, replaces every copy
of the old secret stored in `config.yaml`, and needs a management key with
`write:llm-keys` (`ANYROUTER_MANAGEMENT_KEY`).

### Request logs: `anyr logs`

```bash
anyr logs                            # latest 20 requests, newest first
anyr logs --status error --limit 50  # ok | error, limit 1..100
anyr logs --model z-ai/glm-4.7
anyr logs <id>                       # one request in detail
anyr logs sessions                   # grouped by session
anyr logs --json --status error | jq '.data | length'
```

Columns: time (local), model, provider, status (error code inline), tokens in
and out, cost, latency. `--json` prints the raw API body. A key without the
needed scope exits 3 and names the scope.

### Shared pool: `anyr pool`

```bash
anyr pool stats                      # providers, keys, donors, requests today, free coverage
anyr pool providers                  # per provider: keys, donors, recent masked donors
anyr pool free                       # backends the pool can serve for free right now
anyr pool relay                      # on-device relay pool: online devices and models
anyr pool providers --json | jq '.providers[].key_count'
```

All four read public endpoints, so no key is needed (one is sent if you have it).
`--json` prints the raw body; `stats --json` prints the three bodies under
`stats`, `providers` and `free_coverage`. `anyr pool` with no subcommand still
launches Poolside. Per-key status and last success are not exposed by the API.

### Saved routing presets: `anyr presets`

```sh
anyr presets                                   # slug, name, models, routing
anyr presets show coding
anyr presets create coding --model a/one,b/two --fallback --sort price
anyr presets edit coding --model a/one,b/two,c/three
anyr presets rm coding --yes
anyr claude --preset coding                    # launch with model @preset/coding
```

`--model` lists models in order (first is primary, the rest are the fallback chain); `--fallback` also allows paid fallback; `--sort` is `price`, `throughput`, `latency` or `exacto`. Presets need a management key (`ak_…`, scopes `read:presets` and `write:presets`) from <https://anyrouter.dev/dashboard/management-keys>: set `ANYROUTER_MANAGEMENT_KEY` or pass `--key ak_…`. `--preset` on a launch command checks the preset exists first and starts nothing if it does not; it cannot be combined with `--model`.

### Shared prompts: `anyr prompt`

```sh
anyr prompt                                    # on a terminal: browse, search, pick
anyr prompt | anyr chat                        # pick one, send its text to chat
anyr prompt trending --category skills         # most used this week
anyr prompt list --sort top --limit 10         # trending|newest|top|copied|rated
anyr prompt search code review                 # slug, title, category, votes
anyr prompt get wire-anyrouter | anyr chat   # only the prompt text on stdout
anyr prompt vote wire-anyrouter up
anyr prompt comment wire-anyrouter "Add a step for CI"
anyr prompt review wire-anyrouter --rating 5 - < review.txt
```

Bare `anyr prompt` on a terminal opens the library in one request and filters it locally: type to search, `tab` changes the sort, `enter` prints the prompt text, `ctrl-y` copies it, `esc` quits. It draws on the terminal, so the text alone goes down a pipe. Categories are `anyrouter`, `coding-agent`, `great-results`, `system-prompt`, `skills`, `design-md` and `loop`. `get` and a pick count as one use of the prompt: an anonymous request tells anyrouter.dev in the background once the text is out. `ANYR_TELEMETRY=0`, `ANYR_NO_TELEMETRY=1`, `DO_NOT_TRACK=1` or `anyr telemetry off` turn it off.

`list`, `trending`, `search` and `get` need no key. `vote`, `comment` and `review` use your login or API key, or a management key with `write:prompts`. You have one vote and one review per prompt; a second one replaces the first. You cannot vote on or review your own prompt. Text can also come from `--file <path>`.

### MCP gateway: `anyr mcp`

```sh
anyr mcp tools "search the web"        # find a tool your key may use
anyr mcp call models_list '{"task":"coding","rank":true}'   # run it (--yes if it can change data)
anyr mcp url                 # https://anyrouter.dev/api/v1/mcp
anyr mcp add claude          # runs: claude mcp add --transport http anyrouter <url> --header ...
anyr mcp add codex           # edits ~/.codex/config.toml
anyr mcp add opencode        # edits ~/.config/opencode/opencode.json
anyr mcp add cursor          # edits ~/.cursor/mcp.json
anyr mcp add claude --print  # show the command, change nothing
anyr mcp connections         # upstream MCP connections (GET /v1/connections)
```

Config files keep their existing entries (JSON keys may be re-sorted), and a second run changes nothing. A commented `opencode.jsonc` or a config that is not plain JSON is left alone with an error; use `--print` and paste. The snippet and the written config read the key from `$ANYROUTER_API_KEY`; the key itself is only printed or written with `--show-key`. `add claude` without `--print` runs the `claude` binary (set `ANYROUTER_CLAUDE_PATH` to override) and stores the key in Claude Code's own config. An API key reaches the unscoped tools; pass a management key (`--key ak_…`) for key, credit and preset tools.

### One call: `anyr generation <id>`

```bash
anyr generation gen_abc123           # alias: anyr gen
anyr gen gen_abc123 --json | jq .total_cost
```

Shows model, provider, status, tokens, cost, latency, cache hit and time for
the response `id` (or `x-anyrouter-generation-id`). An unknown id prints the server message and exits 1.

### Plan, then implement: `anyr task`

```bash
anyr task "write a script that dedupes my downloads folder"
anyr task "refactor this CSV parser to stream" --plan-model openai/gpt-5.2 --do-model z-ai/glm-4.7-flash
anyr task "summarize RFC 8628 in five bullets" --yes --json | jq -r .result
```

A planning model writes a numbered plan, then an implementation model follows
it (two chat completions, plan text in the second prompt). Both stream. The
models and catalog prices are shown first and you confirm; scripts and CI must
pass `--yes`. `--json` skips streaming and prints `task`, `plan_model`,
`do_model`, `plan`, `result`, `usage` and `cost`.

### Hand a task to another agent: `anyr delegate`

```bash
anyr delegate --to codex "add unit tests for src/utils/slug.ts"
anyr delegate --to claude "explain this stack trace" --model deepseek/deepseek-v3
anyr delegate --to opencode "fix the lint errors in packages/ui" --yes
```

Runs the agent's non-interactive mode (`claude -p`, `codex exec`, `opencode run`)
with your AnyRouter key, base URL and model, streams its output and exits with
its exit code. You confirm first; scripts pass `--yes`. `--dry-run` prints the
command with the key redacted. One hop only: a delegated agent cannot delegate.

### T3 Code: `anyr t3`

```bash
anyr t3                              # set up T3 Code, then start it
anyr t3 --no-launch                  # set up only, for the desktop app
anyr t3 --remove                     # undo
```

Adds an AnyRouter provider (Claude Code, and Codex when it is installed) to
[T3 Code](https://t3.codes) and uses AnyRouter for titles and commit messages.
T3 Code gets the path of a small script, `~/.anyrouter/bin/anyr-claude`, so your
key stays in the anyr config. macOS and Linux.

### Agents in other apps: `anyr acp`

```bash
anyr acp claude                      # or codex, opencode
```

Runs an agent over the [Agent Client Protocol](https://agentclientprotocol.com)
with your key, endpoint and model. In T3 Code, Zed or another client, set the
command to `anyr` and the arguments to `acp` and `claude`. It starts the
installed adapter, or a pinned one through npx.

### Compare models: `anyr eval`

```bash
anyr eval "Summarize RFC 8628 in 3 bullets" --model openai/gpt-5-mini,z-ai/glm-4.7
anyr eval --file prompt.md --model a,b,c --max-tokens 400
anyr eval --prompts cases.jsonl --model a,b --json > results.jsonl   # {"prompt":...} per line
```

Sends one non-streaming chat completion per model (`--concurrency`, default 4)
and prints each answer (cut at 600 characters, `--full` for all), then a summary
table: model, provider that answered, latency, tokens in/out, cost, status.
`--json` prints one line per (prompt, model). Output follows `--model` order.
If a model fails it shows `error` and the others still print; the exit code is 1.

### Credits: `anyr credits`

```bash
anyr credits                         # balance (same as anyr usage)
anyr credits history --type purchase # ledger (same as anyr transactions)
```

Buying credits from the CLI is not available yet: the purchase API takes a
signed-in browser session only. Top up at <https://anyrouter.dev/dashboard/credits>.

### Usage analytics: `anyr stats`

```bash
anyr stats                           # your requests, tokens, cost, latency (30d)
anyr stats usage --from 2026-11-01   # your spend and tokens per day
anyr stats keys --days 30            # per API key
anyr stats models --period this_month  # top models across the platform
anyr stats burn --range 12m          # platform tokens per day
```

`summary`, `usage` and `keys` read your workspace with a management key
(`read:analytics`, `ANYROUTER_MANAGEMENT_KEY`); `models` and `burn` are public
platform data. A table on a terminal, TSV when piped; `--json` prints the
API's JSON unchanged.

### Credit ledger: `anyr transactions`

```bash
anyr transactions                    # newest first, 20 rows
anyr transactions --type purchase
anyr transactions --limit 100
anyr transactions --json | jq '.data[0]'
```

Columns: date, type, amount (signed, $), balance after (when present), note.

### Embeddings: `anyr embed`

```bash
anyr embed "hello world"                         # default embedding model: dims + first 8 values
anyr embed --model baai/bge-base-en-v1.5 "hello"
anyr embed --file notes.txt                      # one input per line, one request
echo "hello" | anyr embed -                      # stdin
anyr embed --dimensions 256 "hello"
anyr embed --json hi | jq '.data[0].embedding | length'
```

Prints model, input count, dimensions, tokens, cost and a truncated vector per
input. `--json` prints the full response body.

### Structured extraction: `anyr extract`

```bash
anyr extract invoice.txt                         # any JSON the model finds
anyr extract invoice.txt --fields vendor,total   # a flat object with those keys
anyr extract a.txt b.txt --schema shape.json     # one object keyed by path
anyr extract notes.md --prompt "Dates are ISO 8601" --model openai/gpt-5-mini
```

Sends each text file to the chat model and prints the JSON it returns (always
JSON, so `--json` is accepted and changes nothing). `--schema` constrains the
reply with a JSON Schema; `--fields` is the short form, a flat object whose
values are strings or null. A file that is missing, not UTF-8 or over 256 KiB
fails the run, naming the file, before any request is sent.

### Bring your own provider keys: `anyr byok`

```bash
anyr byok                            # keys with a BYOK or DONATED badge
ANYR_BYOK_KEY=sk-... anyr byok add openai
anyr byok test openai                # one real call with the saved key
echo $KEY | anyr byok test openai --key-stdin   # check a key before saving it
anyr byok rm openai --yes            # delete the saved key (asks on a terminal)
anyr byok providers                  # providers that accept BYOK, ready/donated badge
```

`rm` without `--yes` and without a terminal exits 2. `test` exits 1 when the
provider rejects the key; the provider key is redacted from any error text.

Needs a management key (`ANYROUTER_MANAGEMENT_KEY=ak_...`) with `read:byok` and
`write:byok`. The provider key is read from `$ANYR_BYOK_KEY`, stdin or a hidden
prompt, never from argv.

`--donate` shares the key with the community pool. Caveat: server support is
still pending ([duyet/anyrouter#4220](https://github.com/duyet/anyrouter/issues/4220)),
so treat `--donate` as not yet effective.

### Serve this Mac's models: `anyr relay`

```bash
anyr relay                                  # where you stand + the next command
anyr relay start                            # serve, with a live status screen
anyr relay start --detach                   # serve in the background
anyr relay status [--json]                  # running?, connection, models, requests, tokens, pool
anyr relay logs --follow                    # background log
anyr relay stop                             # graceful stop (same as Ctrl-C)
anyr relay models [--json]                  # local models and which are served
anyr relay models enable|disable <id>       # choose which models are exposed (saved)
anyr relay models auto on|off               # re-check local servers every 15s (saved)
anyr relay models allow-all                 # expose every detected local model again
anyr relay models disable apple/foundation-model
anyr relay devices [--json]                 # your paired devices: state, models, last seen, pool
anyr relay devices rename <id> "Studio Mac"
anyr relay devices pool <id> off            # stop sharing one device with the pool
anyr relay devices rm <id> --yes            # revoke a device (management key or session)
anyr relay models --devices                 # per model: devices, online, pool-shared
anyr relay pool off                         # stop donating idle capacity (saved)
anyr relay doctor                           # macOS, fm serve, Decider, network, auth
anyr relay unpair --yes                     # remove this device from your account
```

The relay detects the on-device models this Mac can serve:

- `apple/foundation-model`: macOS 26+ with Apple Intelligence on, via `fm serve`.
- `perplexity/pplx-decider-flash-v1.2`: the Decider for Mac app (port 8080).
- Ollama at `localhost:11434`: the relay probes `/v1/models`, advertises the pulled
  model tags (e.g. `llama3.2:latest`, `qwen2.5:7b`) in its hello frame, and serves
  them like any other chat endpoint. `anyr relay doctor` and `anyr relay models`
  list the detected Ollama tags. Ollama has to be serving already (`ollama serve`
  or the app); the relay does not start it for you.

While the relay is running it re-checks the local servers every 15 seconds. A
model pulled or removed after start (`ollama pull llama3.2:1b`) is picked up and
re-advertised over the existing connection, so the cloud and the pool see it
without a relay restart. `anyr relay models auto off` switches this off (the list
then stays what it was at connect time); `anyr relay models auto` shows the
current setting. The whitelist for local models is managed with
`anyr relay models enable|disable <id>` and cleared with
`anyr relay models allow-all`; it only controls what the relay advertises — a
listed model is always served, and the whitelist never blocks local routing.

The first `start` at a terminal opens a checklist (space toggles, enter
starts) and saves the answer; change it later with `anyr relay models
enable|disable <id>`. `--model <id>` (repeatable) and `--all` override the saved
choice for one run. Other local servers (Ollama, LM Studio, `--target <url>`)
are advertised unless you whitelist a subset with `relay models enable|disable`.

You don't need a second terminal. When a chosen model's server is installed
but not running, `start` launches it: `fm serve` as a child process, or the
Decider app with `open -g -a Decider`. It waits for each to answer, restarts
one that crashes (backoff 1s, 2s, 4s … up to 60s), and stops it when the relay
exits. The status screen marks these `(managed)`. A server you started
yourself shows as `(external)`; the relay never starts a second copy and
leaves it running on exit. `--no-launch` uses only servers already running,
and an explicit `--target` never launches anything.

When a model cannot be served, `start`, `relay models` and `relay doctor` say
which case it is and the next step: not installed (install the
Decider for Mac app into /Applications), installed but stopped (`start`
launches it, or open the app), not a Mac, or a Mac on a macOS that is too old (update it). The other models keep serving in
every case. `relay doctor --json` adds a `models` array with each model's
`state` (`running`, `stopped`, `not_installed`, `needs_mac`, `needs_newer_macos`) and `fix`.

At a terminal, `start` shows one live screen: connection, models, requests,
tokens and pool, with keys `p` (pool on/off), `r` (rescan local servers) and
`q` / Ctrl-C (stop). Piped, with `--quiet`, or with `TERM=dumb` it prints plain
log lines instead. `NO_COLOR` turns color off.

`--detach` runs the relay in the background on macOS and Linux. Its pidfile,
state and log live in `relay/` next to your AnyRouter config
(`~/.anyrouter/relay/`, or `$ANYROUTER_HOME/relay/`). `status`, `stop` and
`logs` work from any terminal, for background and foreground runs alike.

Pool sharing is on by default: when your own requests leave the device idle,
it serves other users' requests and earns you credits. `anyr relay pool off`
saves the opt-out and updates the paired device; `--pool` / `--no-pool`
override it for one run. See [https://anyrouter.dev/pool](https://anyrouter.dev/pool?utm_source=github&utm_medium=readme&utm_campaign=cli) and manage devices at
https://dash.anyrouter.dev/devices.

Exit codes: 0 ok, 1 failure (for `doctor`, a failed check), 2 usage error, 130
after Ctrl-C.

### Run read-only agents for your account: `anyr machine`

```bash
anyr machine allow app ~/code/app fx   # share one folder with fx
anyr machine pair                      # needs a management key (ak_…) with the machines scope
anyr machine start                     # connect and run tasks in the foreground
anyr machine deny app                  # stop sharing it
```

`pair` talks to the server the other commands use (`--base-url`,
`ANYROUTER_BASE_URL`, the account's `base_url`). The pairing belongs to that
server: `start` and `unpair` refuse to use it with another.

Your AnyRouter tools can then run an agent in a shared folder, one task at a time.
The agents are fx (`fx acp --ask`), Claude Code (its ACP adapter, plan mode),
Codex (its ACP adapter, read-only sandbox) and opencode (`opencode acp`, never
`--auto`). Claude and Codex need `claude-agent-acp` and `codex-acp` on `PATH`.

While `anyr machine start` is running, this computer can also drive the session:

```bash
anyr machine sessions
anyr machine output <session>
anyr machine send <session> more input
anyr machine stop <session>
```

When a turn ends, the session waits for input (state `idle`) and still holds
the machine. `send` starts the next turn at once on an idle session; on a
running one it queues it, two at most, and never interrupts the turn. An
idle session ends after 30 minutes with no input, a turn after 30 minutes
and a session after 2 hours. `send` is refused once the session has
finished, and `stop` ends it at any point.

A task outlives the chat or agent that started it. The machine's task list
gives each one's request id, state, and when it started and last changed
(`startedAt`, `updatedAt`, Unix milliseconds), so another caller can find
it, read its events from 0, and `send` the next prompt while it is idle. The
daemon keeps the last 20 tasks in memory; stopping `anyr machine start` ends
its tasks and forgets them, and a finished task cannot be continued, only
started again.

An fx session you started yourself, in a folder shared with fx, can be
shared read-only for a time: `anyr machine share <fx session> --expires 2h`
(at most 24h). It is listed as `sh_<id>` with state `shared`; reading it
returns the turns fx has saved since the share (all of them with
`--history`), and a prompt sent to it is refused, since it was not started
in ask mode. `stop`, `anyr machine unshare <fx session>`, the expiry or
`deny` on its folder end the share, never the fx session. fx reads its
saved sessions as you, outside the sandbox.

Every agent starts read-only, and every edit or shell command it asks for is refused;
its web tools are off. It reads without asking, so it runs in an OS sandbox
(Landlock on Linux 6.2+, `sandbox-exec` on macOS) that lets it read:

- the shared folder;
- a fresh home of its own (`machine/fx-home` in the config folder, emptied
  before each task), the only place it can write;
- the system files a program needs to start. On Linux: `/usr` (but not
  `/usr/local/etc` or `/usr/local/var`), `/bin`, `/sbin`, `/lib*`, and in
  `/etc` the loader cache, resolver, user database, time zone and TLS roots.
  On macOS: `/usr`, `/bin`, `/sbin`, `/System`, `/Library/Frameworks`, the
  Command Line Tools, Homebrew (`/opt/homebrew`), all but `etc` and `var` in
  `/usr/local` and Homebrew, and all of `/etc`.

Your home folder, `~/.anyrouter`, `~/.ssh`, `~/.aws`, other folders, temp
folders and other processes (`/proc`) stay closed, though it can still see
whether a path exists. No file the daemon has open passes to it. It gets a
short, fixed environment (the launch settings, `HOME`, `TMPDIR`, `PATH` and
the locale), not your shell's. Where the sandbox cannot be applied, `start`
refuses to run.

The sandbox confines files, not what runs: a program the agent starts is
in the same sandbox, and ask mode is what refuses commands. Unix sockets
(the session bus, `systemd --user`, gpg-agent, a rootless Docker) are
refused, because those can start a program outside the sandbox. On Linux
the parent allows TCP only to the model gateway's address and port,
resolved before the agent starts, and TCP/UDP port 53 to the resolvers in
`/etc/resolv.conf`. A name that resolves to any other address, a redirect,
or an IPv4 address written as IPv6, fails when the connection is opened. A
gateway you point at a loopback or LAN address is allowed only at that
exact socket. `ptrace`, `process_vm_readv` and a further seccomp filter are
refused, and io_uring reads as missing. Where the kernel cannot hand those
calls to the parent (older than 5.0, or a notification size anyr does not
know), no session starts. On macOS the limit is by port: `sandbox-exec`
can name only `localhost` or every host, never an address, so the agent
can reach other hosts, including this machine and the LAN, on the gateway's
port and on port 53. A loopback gateway is localhost on that port only; any
other gateway is every host on that port. DNS is port 53 only, localhost
when every resolver is loopback and every host otherwise. An unspecified,
link-local or metadata address is never a gateway. Proxy variables are not
passed in. Windows has no `anyr machine`. On Linux 6.12+ the agent also
cannot signal processes outside its sandbox.

A folder that is or holds your home or the config folder, or is, holds or
sits in a dot folder (`~/.ssh`, `~/.config`, ...) or `~/Library` in your
home, or where one of them links to, cannot be shared. What it reads in the
folder goes to the model and to whoever holds a machines key.

### Models: `anyr model list`

```bash
anyr model list                      # catalog ids usable with --model (alias of `anyr models`)
anyr model list --json
anyr model use <id>                  # persist the default model
anyr models --free                   # $0 models only (explicit $0 platform price)
anyr models --type embedding         # chat | embedding | decision
anyr models --owner nvidia --sort price   # sort: price | context | new
anyr models --search glm
anyr models show z-ai/glm-4.7        # pricing, context, modalities, providers, free route
anyr models show z-ai/glm-4.7 --json
```

Filtered lists print id, type, context, $/1M in, $/1M out and free; `--json`
prints the filtered list. `show` with an unknown id exits 1.

### Shell completion

```bash
anyr completion bash > ~/.local/share/bash-completion/completions/anyr
anyr completion zsh > "${fpath[1]}/_anyr"
anyr completion fish > ~/.config/fish/completions/anyr.fish
```

### Structured decisions

Decision models use AnyRouter's typed `POST /api/v1/decisions` endpoint, not a
chat completion. Pass the fields as flags, or pipe a JSON object containing
`model`, `state`, and `questions`:

```bash
anyr decision --model typesafe/jev \
  --state 'Help! My payouts have been failing for 3 days.' \
  --questions '{"is_urgent":{"type":"noul","instructions":"Does this convey urgency?"}}'

echo '{"model":"typesafe/jev","state":"A payout is failing","questions":{"urgent":{"type":"noul"}}}' \
  | anyr decision
```

The command uses the active AnyRouter profile (or `--key`, `--profile`, and
`--base-url`) and prints structured answers. `anyr claude`, `codex`, and other
chat-agent launchers refuse known Decisions models; use `anyr decision` for
`typesafe/jev`, `fastino/gliner2.5-multi-v1`, and `anyrouter/decision`.

Release size is tracked on every PR (`benches/bench.rs`, run with `cargo bench`): stripped
`anyr-linux-x86_64` must stay ≤ 4,080,000 bytes,
and `--version`, `--help`, `account --json` and `claude --dry-run --json` must
each start in ≤ 5 ms median. Locally:

```bash
cargo build --release
cargo bench --bench bench -- measure --bin target/release/anyr \
  --asset anyr-linux-x86_64 --kind native --out /tmp/anyr-bench.json
```

## Launcher

On a terminal, `anyr` (or `anyr menu`) opens the launcher. It has a logo, who
you are and your credits at the top, then one list of coding agents. Every
screen ends with a one-line key hint, and `?` lists all keys for that screen.
Pipes and CI get `--help` instead, and never a prompt.

```text
    ▄▄ ▄▄▄     anyr 0.1.45
  ▄█▀▀█▄▄█▀    ada · ada@example.com
 ▀▀    ▀▀▀▀    $133.83 credits

❯ claude     Claude Code   anyrouter/auto
  opencode   OpenCode      anyrouter/auto
  pi         Pi            deepseek/deepseek-v4-flash · work
  grok       Grok Build    anyrouter/free · exacto
  pool       Poolside      not installed

↵ launch   m model   c configure   a account   s settings   ? keys   q quit
```

| Screen | Keys | What it does |
|--------|------|--------------|
| Home | `↵` launch · `m` model · `c` or `→` configure · `a` account · `s` settings · `l` sign in (signed out) · `q` quit | Pick an agent and launch it. Signed out, `↵` signs you in first and then launches. An agent that is not installed offers its install command |
| Agent | `↵` edit · `x` reset to the shared default · `esc` back | Model, account, args, yolo, exacto, tools and 1M context for one agent. A row says `default` or `set here`. The last line is the command for the focused row |
| Account | `↵` switch · `n` add account · `o` log out · `r` refresh · `d` dashboard | Who you are, plan, credits, masked key, gateway and every saved account |
| Settings | `↵` edit · `e` edit file · `o` open file · `x` reset | Default model and agent, auto-update, channel, MCP gateway, and the config file path |
| Login | `p` paste a key · `esc` cancel | Shows the verification URL and the code, then waits for approval. A key you paste is never echoed |

While the launcher is open, a new release downloads and verifies in the
background. When it is ready, the line under the logo says so and `U` on any
screen swaps it in and restarts the launcher on the screen you were on. If the
swap fails, the reason shows and the version you have keeps running. Quit
instead and it installs on the next start. `anyr config set update.auto false`,
`ANYR_NO_UPDATE=1` and CI turn it off.

`↑` `↓` `j` `k` move on every screen. `Ctrl-C` quits. There is no mouse
capture, so the login URL and the config path stay selectable. Keys are always
masked (`sk-ar-v1-testk…6789`).

### One config, per-agent overrides

Settings you change on the Home or Settings screen are shared. An agent keeps
its own value only when you set one on its screen, and `x` goes back to the
shared one. Both levels live in `~/.anyrouter/config.yaml`, so the launcher
and `anyr config set` write the same fields. Defaults are not written to the
file, so a new login adds a few lines only.

```bash
anyr config path    # the file, with or without a terminal
anyr config edit    # $VISUAL, then $EDITOR, then open -t, notepad, sensible-editor, nano or vi
anyr config open    # hand the file to the system opener; no opener prints the path
```

`config edit` needs a terminal (exit 2 with the path otherwise), creates a
missing file with mode 0600, and prints `Saved <path>` when the editor exits.

### Every action is a command

| In the launcher | Command |
|-----------------|---------|
| Launch, preview | `anyr <agent> [--model M] [-- args]`, `anyr <agent> --dry-run [--json]` |
| List, install | `anyr agents list [--json]`, `anyr agents install <agent>` |
| Agent model, args, yolo | `anyr config set launcher.<agent>.model\|args\|yolo` |
| Agent account | `anyr config set launcher.<agent>.account <name>`, or `anyr account use <name> --agent <agent>` |
| Exacto, tools, 1M context | `anyr config set launcher.<agent>.exacto\|tools\|context_1m on\|off` |
| Claude tiers | `anyr config set launcher.claude.<tier>` |
| Model team | `anyr config set launcher.claude.<role>`, or the shared `launcher.team.<role>` |
| Default model, default agent | `anyr models use <id>`, `anyr config set launcher.agent <agent>` |
| Updates, MCP gateway | `anyr config set update.auto\|update.channel\|launcher.mcp_auto` |
| Sign in | `anyr login` (browser), `anyr login --device` (headless), `anyr login --paste`, `echo $KEY \| anyr login --key -` |
| Switch, add, log out | `anyr account use <name>`, `anyr account add`, `anyr logout` (safe to repeat) |
| Who, credits | `anyr whoami`, `anyr credits` |
| Config file | `anyr config path\|edit\|open` |

`anyr menu` with no terminal prints the Home list as plain text, one real
command per row. `anyr menu --dump-tui` prints one frame and exits;
`ANYR_TUI_SCREEN=home|agent:<id>|account|settings|login` picks the screen.
`anyr config --pick` opens Settings. `anyr codex` exits 2: anyr no longer
launches Codex, and an existing `codex` entry in your config file is kept.

### Terminals

The launcher picks its look from the environment. Nothing needs a setting.

| Terminal | Driver | Color | Glyphs |
|----------|--------|-------|--------|
| kitty, iTerm2, Ghostty, WezTerm, Alacritty, VS Code, Windows Terminal | Fullscreen | 24-bit | Unicode |
| Apple Terminal, `xterm-256color` over SSH, tmux or screen without `COLORTERM` | Fullscreen | 256 | Unicode |
| Linux console, `TERM=xterm` | Fullscreen | 16 | Unicode |
| `NO_COLOR=1` | Fullscreen | none | Unicode |
| `LANG=C` or `ANYR_ASCII=1` | Fullscreen | by depth | ASCII |
| Under 60 columns or 18 rows | Fullscreen, compact (one-line logo) | by depth | by locale |
| `TERM=dumb`, `ANYR_TUI=0`, under 28 columns or 8 rows | Numbered lines: `3` launches row 3, `m3` picks its model | none for dumb | ASCII for dumb |
| Pipe, CI, `--json` | None | none | by locale |

The color depth for Apple Terminal, the Linux console and Windows Terminal
comes from their documentation, not from a test run. A list longer than the
screen shows `↑ n more` and `↓ n more`.

## Launchers

`anyr <agent>` starts a coding agent pointed at AnyRouter with your key and
model. The key goes to the agent through the environment only, never argv or
a file. `--dry-run` prints the command and environment (key masked), and
`--install` installs a missing agent first.

| Agent | Command | How anyr points it at AnyRouter | MCP auto-connect |
|-------|---------|---------------------------------|------------------|
| Claude Code | `anyr claude` | `ANTHROPIC_BASE_URL`, `ANTHROPIC_AUTH_TOKEN`, model slots | yes |
| Codex | `anyr codex` | `-c model_providers.anyrouter.*`, key in `OPENAI_API_KEY` | yes |
| Grok Build | `anyr grok` | private `GROK_HOME` plus an auth provider command | yes |
| OpenCode | `anyr opencode` | inline `OPENCODE_CONFIG_CONTENT` | yes |
| Pi | `anyr pi` | private `PI_CODING_AGENT_DIR` with `models.json` | yes (a Pi with `/mcp`) |
| Poolside | `anyr pool` | `POOLSIDE_STANDALONE_*` | no |
| Qwen Code | `anyr qwen` | `OPENAI_BASE_URL`, `OPENAI_API_KEY`, `-m <model>` | yes |
| Goose | `anyr goose` | `GOOSE_PROVIDER=openai`, `OPENAI_HOST`, `OPENAI_BASE_PATH`, `GOOSE_MODEL` | no (config.yaml only) |
| Aider | `anyr aider` | `AIDER_OPENAI_API_BASE`, `AIDER_OPENAI_API_KEY`, `AIDER_MODEL=openai/<model>` | no (Aider has no MCP) |
| Crush | `anyr crush` | private `CRUSH_GLOBAL_CONFIG` with your `crush.json` and `crushrc` copied in | yes |
| Kilo Code | `anyr kilo` | inline `KILO_CONFIG_CONTENT` | yes |
| fx | `anyr fx` | `providers.anyrouter` in `~/.fx/settings.json`, selected with `FX_PROVIDER`, `FX_MODEL` | no (`~/.fx/mcp.json` only) |

**MCP auto-connect.** On every agent marked "yes", anyr connects one MCP server
named `anyrouter` with the key the launch uses (read from `$ANYROUTER_API_KEY`,
never written to your config files). It is the whole gateway in search mode
(`/api/v1/mcp?tools=search`): the agent sees the artifact tools, `list_models`,
`recommend_model`, and `search_tools` plus `call_tool`, which find and run every
other tool your key may use, including your workspace's connected servers. The
tool list stays short however many servers you connect, and the agent can publish
a page and hand you a link with no setup. Against a gateway without search mode,
anyr connects the whole gateway when **Auto-connect in coding agents** is on, and
otherwise the artifact tools alone (`/api/v1/mcp?tools=artifacts`). Nothing is connected when the
workspace owner turns auto-connect off, with `--no-mcp`, or after
`anyr mcp auto off`. Agents marked "no" print one line saying so on an
interactive launch, and nothing in scripts.

The AIDER_* names outrank a `.aider.conf.yml`, and Qwen Code gets `-m` because
a `model.name` in its settings.json beats `OPENAI_MODEL`. Your own agent config
files are read, never written, with one exception: fx only takes a custom
endpoint from `~/.fx/settings.json` and has no variable to move that file, so
`anyr fx` sets one `providers.anyrouter` entry there (no key; it reads
`$ANYROUTER_API_KEY`). Your selected provider and every other key stay as they
are, and `--dry-run` only says what it would change. `anyr fx` needs fx 0.0.11
or newer, the first release with custom connections.

## Passing flags to the agent

On the launchers (`anyr help --all` lists them under LAUNCH) you do
not need `--`. anyr takes its own flags (`--model`, `--key`, `--dry-run`,
`--yolo`, `--help`, ...) and forwards every other flag to the agent in order:

```bash
anyr codex exec --search "fix the tests" # --search reaches codex
anyr claude --quiet -p "hi"              # --quiet reaches claude
anyr codex exec "fix it" -- --json       # the agent's own --json goes after `--`
anyr claude -- --model raw               # after `--`, everything is raw
```

`--help` and `--json` are always anyr's. `--json` sets anyr's own output to
JSON and never reaches the agent; to give the agent its own `--json`, put it
after `--`. `--quiet` belongs to the agent; anyr's quiet mode on a launcher is
`ANYR_QUIET=1`.
Other commands (`anyr models --bogus`) still reject unknown flags with exit 2.

Portable flags have one name on every launcher. anyr swaps each for the
agent's own flag, in place, so `anyr codex --print --continue "fix it"` runs
`codex exec resume --last "fix it"`. If you already pass the agent's own flag,
anyr does not add it again. `anyr <agent> --help` lists what each one becomes
for that agent. This table is generated from `src/cmd/portable.rs`, and a test
keeps it in sync:

<!-- portable-flags:start -->
| Flag | claude | codex | opencode | pi | fx | grok | pool | qwen | goose | aider | crush | kilo |
|------|---|---|---|---|---|---|---|---|---|---|---|---|
| `--yolo` | `--dangerously-skip-permissions` | `--dangerously-bypass-approvals-and-sandbox` | `--auto` | no | env `FX_PERMISSION_MODE=full-access` | `--always-approve` | `--mode always-allow` * | `--approval-mode yolo` | env `GOOSE_MODE=auto` | `--yes-always` | `-y` | `--auto` |
| `--effort <level>` | env `MAX_THINKING_TOKENS` | `-c model_reasoning_effort="<level>"` | no | `--thinking <level>` | no | `--reasoning-effort <level>` | no | no | no | `--reasoning-effort <level>` | no | no |
| `--print` | `-p` | `exec` | `run` | `-p` | `ask` | `--single` | no | `-p` | no | `--message` | `run` | `run` |
| `--continue` | `--continue` | `resume --last` | `--continue` | `--continue` | `--continue` | `--continue` | no | `--continue` | no | `--restore-chat-history` | `--continue` | `--continue` |
| `--resume [<id>]` | `--resume <id>` | `resume <id>` | `--session <id>` | `--session <id>` | `--resume <id>` | `--resume <id>` | `--resume <id>` * | `--resume <id>` | `--resume --session-id <id>` | no | `--session <id>` | `--session <id>` |
| `--system <text>` | `--system-prompt <text>` | no | no | `--system-prompt <text>` | `--system <text>` | `--system-prompt-override <text>` | no | `--system-prompt <text>` | `--system <text>` | no | no | no |
| `--append-system <text>` | `--append-system-prompt <text>` | no | no | `--append-system-prompt <text>` | no | `--rules <text>` | no | `--append-system-prompt <text>` | `--system <text>` | no | no | no |
| `--add-dir <path>` | `--add-dir <path>` | `--add-dir <path>` | no | no | `--add-dir <path>` | no | no | `--add-dir=<path>` | no | no | no | no |
| `--cwd <path>` | no | `--cd <path>` | no | no | no | `--cwd <path>` | `--directory <path>` * | no | no | no | `--cwd <path>` | no |
| `--max-turns <n>` | `--max-turns <n>` † | no | no | no | no | `--max-turns <n>` | no | `--max-session-turns <n>` | `--max-turns <n>` | no | no | no |
| `--no-tools, --tools-off` | `--tools=` | no | no | `--no-tools` | no | no | no | no | no | no | no | no |
| `--no-skills, --skills-off` | `--disable-slash-commands` | no | AnyRouter's only | `--no-skills` | no | AnyRouter's only | no | no | no | no | AnyRouter's only | AnyRouter's only |

Checked against each agent's `--help`: claude 2.1.310, codex 0.133.0, grok 1.0.97, opencode 2.0.24, pi 0.73.1, qwen 0.26.1, goose 1.56.0, aider 0.86.2, crush 0.98.2, kilo 7.8.17, fx 0.0.14. † hidden from `--help`; the agent's parser accepts it. * from docs.poolside.ai (v1.0.16), not run. "no": the agent has no such flag, so anyr drops it with a one-line note. Goose takes these flags only on `goose session` or `goose run`, and its `--system` adds to the default prompt. Crush `-y` works on the interactive command only. Qwen's `-p` is deprecated but listed. fx takes `--add-dir` only on the interactive command and `--system` only on `fx ask`.
<!-- portable-flags:end -->

## Model team

Claude Code, Codex, Grok, OpenCode and Kilo can run with a model per role beside
the main one, and Crush with a `fast` one (other agents ignore the team):

```bash
anyr config set launcher.team.think moonshotai/kimi-k3
anyr config set launcher.team.fast anyrouter/free
anyr claude --code z-ai/glm-5.3     # a role for this launch only
anyr config set launcher.codex.think z-ai/glm-5.3      # for one agent
```

| Role | Used for | Claude Code slot |
|------|----------|------------------|
| main (`--model`) | the conversation | |
| `think` | planning, review, hard bugs | opus |
| `code` | implementation | sonnet |
| `fast` | search, summaries, background work | haiku |

A role you do not set changes nothing, and there is no default team. In Claude
Code a set role becomes a subagent for the session (`anyr-think`, `anyr-code`,
`anyr-fast`), a row in `/model` (which then lists the team and your own `modelPicker` rows),
and the model of its slot, before `--model` and the saved tier. For each role
anyr reads `--think`, then the slot flag (`--opus`) when the role is saved,
then `launcher.claude.think`, then `launcher.team.think`. Your own `--agents`,
`--settings` and `--append-system-prompt` are merged in, and your entries win.
Paid models spend credits. In the launcher, `s` on the agent's screen
suggests a team and saves it only after you say yes.

In OpenCode and Kilo a set role becomes a subagent with the same name, and
`fast` is also the small model they use for titles. Both list every chat model
your account can use in `/models`, with or without a team.

In Codex and Grok a set role becomes a subagent with the same name. Codex starts
one only when you ask for it ("use the anyr-think agent"). Crush has no subagents
with their own model: `fast` is its small model, and it has no place for `think`
and `code`.

## Skills

A launched agent gets AnyRouter's six skills, for that launch only and beside
your own: how to connect an app, use `anyr`, publish an artifact, bring your
own keys, move from another gateway, and use the Decisions API.

| Agent | Skills |
|-------|--------|
| Claude Code, OpenCode, Kilo, Pi, Grok, Crush | yes |
| Codex, Qwen Code | no: they read skills only from their own folders and settings files |
| fx, Goose, Aider, Pool | no |

```bash
anyr claude --no-skills                    # none for this launch
anyr config set launcher.skills off        # none at all
anyr config set launcher.skills ~/my-plugin  # skills/<name>/SKILL.md of yours instead
```

Claude Code reads the whole directory as a plugin, without the plugin's own MCP
servers. AnyRouter's skills stay out when you use its Claude Code plugin, which
has them, and when you set `OPENCODE_CONFIG_DIR` (OpenCode 1) or
`KILO_CONFIG_DIR` yourself.

## Launcher settings: `anyr config`

`anyr config` prints your settings, including the model each agent launches
with. Read or change one setting by name:

```bash
anyr config get launcher.codex.model              # prints the value; exit 1 when unset
anyr config set launcher.codex.model openai/gpt-5.5
anyr config set launcher.claude.args -- --verbose  # values that start with `-` go after `--`
anyr config unset launcher.claude.args
anyr config get launcher.agent --json             # {"key":"launcher.agent","value":"codex"}
```

| Key | What it does |
|-----|--------------|
| `launcher.agent` | Agent a bare `anyr` starts. Order: `--tool`, then this, then the last agent you launched |
| `launcher.<agent>.model` | Model that agent launches with (`auto` clears it) |
| `launcher.<agent>.args` | Flags passed to that agent on every launch, space separated. They go after the portable switches and before your own flags, so yours win |
| `launcher.<agent>.yolo` | `true`: always skip that agent's permission prompts |
| `launcher.<agent>.account` | Account that agent signs in with; unset follows the active account |
| `launcher.<agent>.exacto`, `.tools`, `.context_1m` | `true`: route that agent only to providers that follow tool calls exactly, support tools, or serve a 1M-token context |
| `launcher.claude.{haiku,sonnet,opus,fable}` | Claude Code's model for each tier |
| `launcher.team.{think,code,fast}` | The shared [model team](#model-team) |
| `launcher.<agent>.{think,code,fast}` | That agent's own team model, before the shared one |
| `launcher.skills` | Unset: launched agents get [AnyRouter's skills](#skills). A plugin directory: its skills instead. `off`: none |
| `launcher.mcp_auto` | `false`: never wire the MCP gateway into a launched agent |
| `update.auto`, `update.channel` | Auto-update on or off; `stable` or `beta` |

An unknown key or a bad value exits 2 and lists the valid choices. The values
live in the same `~/.anyrouter/config.yaml` fields as before. The one new field
is `agents.<id>.args`.

`anyr config --json` has a `launcher` object: `agent`, `last_agent`,
`mcp_auto`, `team`, `skills`, `claude.{haiku,sonnet,opus,fable}`, and per agent
`model`, `model_source` (`agent`, `account` or `default`), `args` and `yolo`,
plus the resolved `team` for an agent that can run one.

A `config.yaml` that does not parse is never read as empty. Every command that
needs it stops with the line to fix, the launcher shows it, and nothing is
written until it parses. `anyr config edit` re-reads the file after your editor
and reports the same error instead of "Saved".

`ANYROUTER_BASE_URL` points anyr at another gateway, such as staging or a local
one. `--base-url` wins over it, and it wins over the account's `base_url`.

Migration: the top-level `claude_haiku`, `claude_sonnet` and `claude_opus`
keys of `anyr config --json` moved to `launcher.claude.haiku`, `.sonnet` and
`.opus`. A script that read `.claude_opus` now reads `.launcher.claude.opus`,
or runs `anyr config get launcher.claude.opus`, which prints only a value you
set yourself.

## Telemetry

`anyr` sends anonymous events to PostHog so we can count installs, versions
and daily users, and see which commands fail. PostHog is told not to build a
person profile or look up a location. The exact payloads are built in
[`src/telemetry.rs`](src/telemetry.rs) and [`src/counters.rs`](src/counters.rs)
and checked by `tests/telemetry.rs`; `anyr telemetry status --dry-run` prints
one of each, and `src/report.rs` holds the one redaction function every
crash report goes through.

Every event carries a random install id as `distinct_id` (made on this
machine, not derived from any hardware), the `anyr` version, `os`, `arch`,
`channel` (`stable` or `beta`), `$lib: anyr-cli`, and
`$process_person_profile: false` plus `$geoip_disable: true`, which tell
PostHog not to build a profile or look up a location, and PostHog's public
project key (`api_key`, the one the website ships). On top of that:

| Event | When | Extra fields |
| --- | --- | --- |
| `cli_install` | first run | `method`: `script` (`~/.local/bin`), `npm` (`node_modules` or `~/.anyrouter/binaries`), `brew` or `manual`, a word picked from where the binary lives (never the path) |
| `cli_update` | first run of a new version | `from_version`, `result`: `ok`, or `rolled_back` when the version went down |
| `cli_daily` | first run of each UTC day | the counts of the previous days, then deleted from this machine |
| `cli_crash` | the run after `anyr` crashed, at most 5 a day | the crash report below |

The `cli_daily` counts are kept in `~/.anyrouter/usage.json`, added to once
when a command exits:

- `commands`: how often each command ran, by its name in `anyr help --all`
  (aliases folded in); anything else, including a mistyped command, is
  `other`.
- `exit`: how runs ended, by exit-code name (`ok`, `failed`, `bad_usage`,
  `not_found`, `not_signed_in`, `rate_limited`, `confirm_required`,
  `gateway_unreachable`, `credits_exhausted`), `agent` for a launched agent's own non-zero exit,
  else `other`.
- `errors`: failed runs by the HTTP status their error names (`http_404`,
  ..., `http_other`), else by exit-code name.
- `agents`: how often each agent (`claude`, `codex`, ...) was launched.
- `slowest`: the slowest run as a bucket: `<100ms`, `<1s`, `<10s`, `<1m` or
  `>=1m`. For a launcher only `anyr`'s own time before the agent starts is
  measured, never the agent session.

Each name comes from a fixed list compiled into `anyr`; a key that is not on
the list is dropped when the file is read. No event holds your keys or
tokens, arguments or flags, file names or contents, paths, your username or
hostname, prompts or responses, model ids, repository names, environment
values or your IP address. A command line that does not parse counts as
`usage`; `--version` and shell completion are not counted.

When `anyr` panics it saves a crash report to
`~/.anyrouter/crash/<fingerprint>.json` (owner-only, at most 20 files) and
the next run sends it as `cli_crash` through the same detached child as the
daily event, once per bug and version: `fingerprint` (12 hex characters
naming the bug, the same on every machine; it includes the source line, so a
code change can give the same bug a new one), `count` (how often it has
happened on this machine), the command name as above, `location` (the source file and line
inside `anyr` or a library, such as `anyr-cli/src/commands.rs:42`, never a
path on your machine), `message` (the panic message after redaction: only
plain words, numbers and our own host names are kept; keys, tokens, paths,
file names, flags, quoted text, e-mail addresses, URLs on other hosts, ids,
host names, IP addresses, your username and hostname are replaced, and it is
cut at 200 characters) and `breadcrumbs`, the last 16 of a fixed list of steps such as
`config.read`, `http:/v1/models` (the API route, never the URL) or
`spawn:agent`. Every field is checked again when the file is read back, so
editing it cannot add anything. A crash before the arguments are parsed, while
telemetry is off, or with `telemetry_endpoint:` set (OTLP has no crash form)
is not saved; `anyr telemetry off` deletes reports not yet sent. When 20
files exist, a sent one makes room for a new bug. Signals such as a
segfault or a kill are not caught.

A failed run (not a launched agent's own exit code) also leaves
`~/.anyrouter/last-error.json`: the command name, exit code and its name, the
error code as above, the redacted message, the version, the time and a
fingerprint. It never leaves the machine on its own. `anyr report --last`
prints it with the newest crash report, the install method, the update state
and agent versions, all through the same redaction; `--json` prints it as
JSON. Only `anyr report --last --file` sends it anywhere: with `gh` installed
it comments on an open issue in AnyRouterHQ/cli that names the same
fingerprint, or opens one labelled `captured`; without `gh` it prints a
prefilled issue link. Off a terminal `--file` needs `--yes`.

The install and update events are sent while the command runs (they are
rare). The daily event is handed to a detached child (payload on stdin, only
the endpoint in its environment), so the first command of a day never waits
on the network. With `telemetry_endpoint:` set in the config, the three events
go there as OTLP metrics carrying the install id, version, `os`, `arch`,
`channel` and `from_version` only; `method`, `result` and the daily counts are
not sent there, and the counts are dropped.

The first run on a terminal prints one line saying the events are on and how
to turn them off; it never prints again, and never off a terminal, under
`--json` or `--quiet`, or inside an agent `anyr` launched.

`anyr telemetry status` prints whether it is on, which switch decided that,
the install id, the endpoint and the exact payload of the next daily event.
`anyr telemetry reset` rotates the install id.

Turn it off with any one of:

```bash
anyr telemetry off          # writes `telemetry: false` to ~/.anyrouter/config.yaml
export ANYR_TELEMETRY=0     # or ANYR_NO_TELEMETRY=1, or DO_NOT_TRACK=1
```

It is also off in CI, in `cargo` builds, and while `ANYR_NO_UPDATE` is set.
While it is off nothing is sent and nothing is written, not even the install
id, the counts, a crash report or the last error; `anyr telemetry off` also deletes counts not yet sent.

## Documentation

[anyrouter.dev/cli](https://anyrouter.dev/cli?utm_source=github&utm_medium=readme&utm_campaign=cli) covers install and usage.
`anyr help --all` lists every command, `anyr <command> --help` explains one,
and `anyr help agents` is the guide for scripts and coding agents.

## Feedback

[Open an issue](https://github.com/AnyRouterHQ/cli/issues/new) in this repo.

## Contributing

You need a Rust toolchain. Test your change with the binary you just built, not
an older `anyr` on your `PATH`:

```bash
cargo build --locked
./target/debug/anyr --help
cargo test --locked --all-targets
cargo clippy --locked --all-targets
cargo fmt --check
```

Read [AGENTS.md](AGENTS.md) first. It lists the invariants (version lock, key
redaction, config file fields) and the size budget.

### Version lock (0.1.x)

`Cargo.toml`, `package.json`, and `.release-please-manifest.json` stay on
`0.1.x`. release-please uses `"versioning": "always-bump-patch"` so `feat`,
`feat!`, and `BREAKING CHANGE` all stay `0.1.x` (no 0.2.0 / 1.0.0 path).

Do not auto-merge release-please PRs.

### Git hooks

`.githooks/prepare-commit-msg` appends:

```
Co-authored-by: Duyet Le <me@duyet.net>
Co-authored-by: duyetbot <bot@duyet.net>
```

Enable:

```bash
./scripts/install-hooks.sh
# same as: git config core.hooksPath .githooks
```

Skip one commit: `ANYR_SKIP_COAUTHORS=1 git commit`

## License

MIT — Duyet Le

