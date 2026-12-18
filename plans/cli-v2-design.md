# anyr CLI v2: design and plan of record

Status: plan of record, 2026-11-12. Audited at `2032f02` (main) and the installed
`0.1.44-beta.837`. Paths are relative to this repo unless prefixed `api:` (the
`anyrouter` repo). This file is updated as decisions change; the decision log is at
the end.

## 0. The short version

Most of what the owner asked for already exists: profiles, device login, a launcher
for 12 agents, `--json` with an error envelope and exit codes, a staged background
updater with rollback, checksummed installs, 5 platform binaries, 1,166 tests. v2 is
therefore **not a rewrite**. It is: get main green, subtract, close API gaps, make the
machine contract typed, add musl/Windows install paths, add crash and usage
reporting, and ratchet size.

Three findings change the order of work:

1. **Main is red and has cut no beta for 6 pushes.** One test fails on every platform:
   `channel::tests::releases_http_error_403_is_not_bare_api_line` asserts the hint
   contains `setup.sh` (`src/channel.rs:596`) but the message now says `cli.sh`
   (`src/channel.rs:38-39`, changed in `66791b1`). The `beta` job needs
   `[lint, coverage, test, build]` (`.github/workflows/ci.yml:408`), so runs
   42816547685..42967893783 all skipped it. Nothing ships until this is fixed.
2. **Startup is already at the floor.** Measured below: 1.2 to 2.3 ms for every
   local command against a 0.55 ms process-spawn floor. There is no startup project.
3. **`anyr config get` makes two serial network calls** (`fetch_me`, then
   `fetch_credits`, `src/cmd/config_tui.rs:46-47`): p50 369 ms, p95 722 ms. That is
   the one slow "local" command.

## 1. Audit

| Area | Today | Evidence |
|---|---|---|
| Commands | 49 in the registry, 7 groups; 12 launchers | `anyr commands --json` (`commands: 49`); `src/registry.rs:30-33` |
| Size | 3,661,440 bytes (3.49 MiB), glibc dynamic, budget 4 MiB | `ls -l ~/.local/bin/anyr`; `file`; `AGENTS.md` |
| Profile | fat LTO, `opt-level="z"`, `codegen-units=1`, strip, `panic="abort"` | `Cargo.toml` `[profile.release]` |
| Deps | 162 lock packages; ureq 2 + rustls + ring + webpki-roots, tungstenite, ratatui + crossterm, **16 ICU/zerovec crates** via `url`/`idna` | `Cargo.lock` |
| Install | `curl -fsSL https://anyrouter.dev/cli.sh \| bash` to `~/.local/bin`, temp file + rename, sha256 against `checksums.txt`, ad-hoc codesign on macOS, `anyrouter` symlink, removes the old `ar` link | `setup.sh:30,221,233,244,248-252,523-569` |
| Windows install | only through MSYS/MINGW bash; no PowerShell script | `setup.sh:29,149` |
| Auth | device flow `/v1/auth/cli/device/{start,token}`, `--key`, env, paste | `src/auth.rs:1-2,209,280,362` |
| Storage | plaintext `~/.anyrouter/config.yaml`, dir 0700, file 0600 on unix; no ACL work on Windows | `src/config.rs:939-973` (`#[cfg(unix)]` only) |
| Profiles | `profiles` map + `active_profile`; `--profile`, `ANYROUTER_PROFILE`; per-agent `profile`/`api_key`/`default_model`/`args`/`routing` | `src/config.rs:120-130,307,322`; `src/registry.rs:55` |
| Launcher | ratatui HUD on a TTY; help when piped; a line-based fallback already exists for the non-native build | `src/cmd/menu.rs:27-28,292`; `src/tui/*` (3,207 lines) |
| Update | detached `anyr update --auto` at most daily, stages `.anyr.pending`, swaps on next start, keeps `.anyr.prev`, `--rollback`, channels stable/beta; **skipped whenever output is not a TTY** | `src/autoupdate.rs:1-36,51,253-291,353,444` |
| Release | beta on every push to main (5 targets + wasm), stable from release-please tag via `release-binaries.yml`, `checksums.txt`, npm `--tag next` | `ci.yml:171-185,408-436`; `release-binaries.yml:205-233`; `npm-publish.yml:22` |
| CI time | builds 50 to 132 s, tests 77 to 121 s, live e2e 203 s | `gh run view 42967893783` |
| Tests | 1,166 `#[test]` (681 unit, 485 integration); live e2e gated on `ANYROUTER_E2E_API_KEY` | `grep -c`; `tests/e2e_live.rs:1-8` |
| Telemetry | PostHog ping: install, update, daily; random id, version, OS, arch; off in CI | `src/telemetry.rs:1-19,32-33,157-165` |

Measured startup, 200 runs each, this host (`python3` loop, `ANYR_QUIET=1`, stdin null):

| Command | p50 | p95 |
|---|---:|---:|
| `/bin/true` (spawn floor) | 0.55 ms | 0.63 ms |
| `--version` | 1.16 ms | 1.31 ms |
| `--help` | 1.34 ms | 1.44 ms |
| `config path` | 1.45 ms | 1.59 ms |
| `account --json` (reads config) | 1.54 ms | 1.69 ms |
| `update --status` | 1.57 ms | 1.72 ms |
| `claude --dry-run --json` (launcher cold path, warm catalog cache) | 1.91 ms | 2.12 ms |
| `commands --json` | 2.28 ms | 2.54 ms |
| `config get` | **369 ms** | **722 ms** |
| `whoami --json` / `usage --json` (network by design) | 262 / 280 ms | 359 / 751 ms |

Not covered by tests today: the shipped release artifact beyond `--version`/`--help`
(`scripts/smoke-binary.sh:19-29`); musl, Alpine and old glibc; a native Windows
install; `config get` latency; any typed flag schema.

Also found: this machine's updater last checked 110,888 s ago (`anyr update --status`)
because nearly every run here is non-TTY, and because no beta exists to find.

## 2. API gap map

Route families under `api:packages/api-app/src/api/v1/`. "raw" means reachable only
through `anyr api METHOD /path`.

| Family (routes) | CLI today | Priority |
|---|---|---|
| chat, embeddings, decisions, models, providers, generation | `chat`, `embed`, `decision`, `models`, `api providers`, `generation` | done |
| keys (list, create, get, patch, delete) | `keys list/create/show/update/revoke` | done |
| keys rotate, reveal | MISSING | P1 `keys rotate` |
| credits balance, transactions | `usage`, `transactions` | done, rename (section 4) |
| credits/purchase (Polar checkout) | MISSING | P1 `credits topup --amount N` prints the checkout URL |
| analytics (23 GET routes) | only `model-benchmarks` | P1 `stats` (summary, usage-range, top-models, keys-usage, token-burn) |
| logs (list, get, sessions) | `logs`, `logs sessions` | done |
| logs bodies, refusals | MISSING | P2 |
| artifacts publish, ls, rm, visibility, versions | `artifact` | done |
| artifacts download, clone | MISSING | P2 |
| artifacts docs (database), gallery, connections | raw | P3 |
| apps, byok, presets, mcp, hubs, relay, pool stats | covered | done |
| management-keys (list, create, delete) | MISSING; the CLI tells the user to make one on the web (`src/api.rs:381`) | P2, with login minting (section 4.3) |
| billing (subscription, subscribe, cancel, charge-preview) | MISSING | P2 `plan show` read-only |
| alerts (count, ack) | MISSING | P2, shown in `whoami` |
| batch (create, get, cancel) | MISSING | P2 |
| security ip-allowlist, user prefs/privacy, workspaces, referral, pool analytics | raw | P3, stay raw |
| rerank, moderations, documents, audio | raw (scope names only, `src/cmd/key_scope.rs:42-45`) | P3, stay raw |
| admin (254), internal, webhooks, oauth, conversations, community-prompts, profile, playground, e, og | none | not CLI work |

Unknown until checked: which of the P1/P2 routes accept an `sk-ar` key, an `ak_` key
or only a browser session (`requireAuth` accepts sessions and `ak_` keys per
`api:AGENTS.md`). The first task of Phase 3 is that auth matrix; a route that needs a
session cannot ship before login mints a management key.

## 3. Research (sources fetched 2026-11-12)

| Topic | What the references do | Decision for anyr |
|---|---|---|
| Update | gh: no self-update, 24 h notice ([env](https://cli.github.com/manual/gh_help_environment)). uv: `self update` only for script installs ([docs](https://docs.astral.sh/uv/getting-started/installation/)). mise: opt-in auto, skips releases younger than `minimum_release_age` ([docs](https://mise.jdx.dev/installing-mise.html)). bun: `upgrade --canary/--stable` ([docs](https://bun.sh/docs/installation)). vercel: `upgrade --json --dry-run` ([docs](https://vercel.com/docs/cli/upgrade)) | Keep the staged updater. Add a minimum age on beta and promote-after-smoke. |
| Verification | uv and gh: SHA-256 plus GitHub artifact attestations ([uv](https://github.com/astral-sh/uv/releases/latest), [gh](https://cli.github.com/manual/gh_attestation_verify)); mise: minisign on the checksum file | Add attestations (no secret needed). No minisign. |
| Auth | gh: keyring, plaintext fallback, `auth switch`, `GH_TOKEN` wins ([login](https://cli.github.com/manual/gh_auth_login)). wrangler: plaintext default, keyring opt-in ([docs](https://developers.cloudflare.com/workers/wrangler/commands/general/)). AWS: flag, then `AWS_PROFILE`, then default ([docs](https://docs.aws.amazon.com/cli/latest/userguide/cli-configure-envvars.html)). cargo, npm, aws: plaintext ([cargo](https://doc.rust-lang.org/cargo/reference/registry-authentication.html)) | Stay on the 0600 file. anyr already follows the AWS precedence. |
| Keyring cost | Rust `keyring` on Linux needs libdbus at build and run time unless vendored ([crate](https://docs.rs/crate/dbus-secret-service/latest)) | Rejected: breaks static musl and fails headless, where agents run. |
| Agents | gh exit codes 0/1/2/4 ([docs](https://cli.github.com/manual/gh_help_exit-codes)); clig.dev: prompt only on a TTY, never read secrets from flags ([clig.dev](https://clig.dev/)); Arcjet: structured errors with a fix hint, refuse mutations without a flag and print the exact rerun, additive-only fields ([post](https://arcjet.com/blog/designing-a-cli-for-ai-agents)); vercel: `--non-interactive` default for agents | anyr matches most of this. Add typed schema and a confirm-required exit. |
| Size | min-sized-rust lists the same five profile settings anyr uses; the rest is build-std and nightly-only ([guide](https://github.com/johnthagen/min-sized-rust)). No published ureq-vs-reqwest or ratatui numbers found | Easy wins are taken. Next bytes come from deps, found by `cargo bloat`. |
| macOS | curl downloads are not quarantined, so Gatekeeper does not block them ([Apple DTS](https://developer.apple.com/forums/thread/666452)) | Ad-hoc signing is enough. No notarization. |
| Tooling | cargo-dist ships sh/ps1/npm/Homebrew installers and axoupdater, which has no background check ([repo](https://github.com/axodotdev/axoupdater)) | Not adopting: the existing installer and updater do more. |

## 4. Design decisions

### 4.1 Command tree

Grammar is `anyr <noun> <verb>` with `list get create update delete` everywhere, plus
three shortcuts (`login`, `logout`, `whoami`) and `anyr <agent>`.

```
anyr                      launcher on a TTY; short help otherwise
anyr login|logout|whoami
anyr auth list|switch|add|rename|remove|token|status
anyr <agent> [flags] [-- agent args]     claude codex grok opencode pi pool qwen goose aider crush kilo fx
anyr agents list|set|unset|install       per-agent model, profile, key, args
anyr chat | embed | decision | models
anyr keys list|get|create|update|rotate|delete
anyr credits [balance]|history|topup
anyr logs [list]|get|sessions      anyr generation <id>      anyr stats <report>
anyr artifact publish|list|get|download|delete|visibility
anyr apps ...   anyr byok ...   anyr presets ...   anyr mcp ...   anyr relay ...
anyr config get|set|unset|path
anyr update [--check|--rollback|--channel]      anyr telemetry status|on|off|reset
anyr schema [command]     anyr report     anyr api METHOD /path     anyr completion <shell>
```

**Subtract first.** Merges (old name stays a hidden alias, same code path):
`account` into `auth` (both exist, `src/cmd/account.rs`, `src/cmd/auth.rs`); `usage` and
`transactions` into `credits`; `commands` into `schema`; `publish` into `apps publish`;
`menu` into bare `anyr`; `revoke`/`rm`/`ls`/`show` become aliases of
`delete`/`list`/`get`. Proposed removals (**owner decision D1**, because the standing
rule is never remove a feature unasked): `task` (278 lines), `eval` (492), `delegate`,
`onboard` (641), and the `cc`/`poolside` aliases. They are thin wrappers over `chat`
or prompts the website already serves. Until the owner answers they are only dropped
from `help --all`, not from dispatch. `relay` stays: it is a product surface.

### 4.2 Launcher state machine

```
S0 resolve profile -> S1 pick agent -> S2 agent installed? -> S3 pick model -> S4 confirm -> S5 exec
```

| State | Interactive | Non-interactive equivalent | If missing off a TTY |
|---|---|---|---|
| S0 profile | account row in the HUD | `--profile P`, `ANYROUTER_PROFILE`, `agents.<id>.profile`, `--key`, `ANYROUTER_API_KEY` | exit 4 `auth`, hint `anyr login --device` |
| S1 agent | list, last used first | the command itself: `anyr claude` | bare `anyr` prints help, exit 0 |
| S2 install | "Install it?" dialog | `--install`; `anyr agents install <id>` | exit 3 `not_found`, hint with the exact rerun |
| S3 model | picker | `--model M`; saved: `anyr agents set claude --model M` | saved model, else the profile default |
| S4 confirm | Enter | `--yes` | no prompt is ever shown off a TTY |
| S5 exec | exec, forward the exit code | `--dry-run --json` prints argv and redacted env | n/a |

All of this resolves today through `src/cmd/launch.rs` and `config set agents.<id>.*`
(`src/cmd/settings.rs`). The new parts are the `agents` noun (sugar over those config
keys), `agents list --json` (installed, version, bound model, profile, key source) and
one rule: **every HUD action prints its command equivalent on exit**, so a user learns
the scriptable form.

The HUD stays ratatui: measured at 56 KiB with crossterm (section 6), below the
250 KB bar set for replacing it.

### 4.3 Login, profiles, storage

Keep the model: named profiles in `config.yaml`, precedence flag, env, per-agent
binding, active profile. No field is renamed. Changes:

- `auth` is the one noun (`list switch add rename remove token status`); `auth status
  --json` reports per profile: name, masked key, key source, has management key, last
  verified, and exits 0 unless the file is unreadable (gh's rule).
- **Login mints a management key.** The server consent step already accepts
  `management_scopes` (`api:.../auth/cli/consent.post.ts:36,121-145`) but the token
  exchange returns none (`api:.../auth/cli/device/token.post.test.ts:161`). Finishing
  that removes the "go make an `ak_` key on the web" detour (`src/api.rs:381`). It is
  an auth change on the API repo, so it gets an independent reviewer.
- Storage stays a 0600 file. No OS keychain: it needs libdbus on Linux and fails in
  SSH, containers and agent sandboxes, which is where anyr runs. On Windows the file
  lives under the user profile, which is already owner-only by default ACL; add a
  test that asserts the path, not ACL code.
- `--key` on argv stays for compatibility but help recommends `ANYROUTER_API_KEY` or
  `--key-stdin` (new), per clig.dev.

### 4.4 Agent contract (`anyr.schema/v2`)

Kept as is: `--json`, `ANYR_OUTPUT=json`, the stderr error envelope, exit 0 to 5
(`docs/agents.md`), no prompts off a TTY. Added, all additive:

- `anyr schema` prints every command; `anyr schema keys create` prints one. Each
  entry: `flags[{name,type,required,enum,default,env}]`, `args`, `auth`
  (`none|sk|ak`), `mutating`, `idempotent`, `output` (a small JSON Schema), `exits`.
  Today's map lists flag names only (`"flags": ["agent","base-url",…]`). The registry
  becomes one typed table that drives parsing, help, completion and schema; a test
  runs each `--json` command against the mock and validates the output with the
  existing checker (`src/schema.rs`).
- New exit codes: **6 `confirm_required`** (mutating command without `--yes` off a
  TTY; the envelope's `hint` is the exact rerun), **7 `network`** (DNS, TLS, timeout;
  retry is safe), **8 `payment_required`** (HTTP 402).
- Error envelope gains `retryable: bool` and `request_id` when the server sent one.
- Idempotency: `keys create --name N --if-missing` returns the existing key's
  metadata; every `delete` on a missing id exits 0 with `{"deleted":false}` under
  `--if-exists`.
- Not adding `--jq` or `--fields`: agents have `jq`, and a filter engine costs bytes.

### 4.5 Update model

Keep stage, verify, swap on next start, `.anyr.prev` rollback. Changes:

1. Launchers check off a TTY too. `anyr opencode -- run …` is how agent machines use
   anyr, and `skip_reason` returns `not a tty` for them (`src/autoupdate.rs:285-287`).
   Machine-output commands (`--json`) still never check.
2. Beta minimum age of 30 minutes, so a build is only taken after its install-smoke
   job had time to fail and the release was withdrawn.
3. Health check before commit: after the swap, the new binary runs `--version`; on a
   non-zero exit the swap is reverted and the version is recorded as bad in
   `update-state.json` so it is not retried.
4. `update --status --json` is the single source for "what version, what channel,
   what failed".

### 4.6 Telemetry and crash reporting

Starts from `src/telemetry.rs`: a hand-rolled PostHog POST and a hand-rolled
OTLP/JSON payload (`:112`, `:173`). **No OpenTelemetry crates**: the existing code
proves a JSON POST over the ureq client already in the binary is enough.

**Events** (one PostHog event each; counters ride on the daily ping, so volume stays
at about one event per install per day):

| Event | Fields |
|---|---|
| `cli_install` | install id, version, channel, os, arch, method (`script\|npm\|brew\|manual`, from the exe path, `src/autoupdate.rs:311`) |
| `cli_update` | from, to, channel, result (`ok\|rolled_back\|checksum\|download`) |
| `cli_daily` | version, os, arch, channel, plus yesterday's local aggregate: `commands{name:count}`, `exit{class:count}`, `errors{code:count}`, `agents{name:count}`, slowest duration bucket |
| `cli_crash` | fingerprint, version, os, arch, command name, panic location, redacted message, breadcrumbs |

Command names come from the registry (a closed set); an unknown command is counted as
`other`. No arguments, flags, paths, model ids or prompts are ever counted.

**Crash path.** `panic="abort"` still runs the panic hook first. The hook writes
`~/.anyrouter/crash/<fingerprint>.json` with std only: version, os, arch, command
name, `PanicInfo` location, message, and the last 16 breadcrumbs (static strings such
as `config.read`, `http:/v1/models`). The next run's detached daily child uploads it
and marks it sent. Fingerprint = `sha256(location + message shape)[..12]`, without the
version, so one bug is one fingerprint. Candid limit: release binaries are stripped,
so there are no symbolized frames; file:line of the panic is the signal, and signals
such as SIGSEGV or a macOS kill are not caught (the installer already detects the
kill case, `setup.sh:195-200`). `anyr report` prints the same redacted bundle and
files it (section 5.4).

**Server side: no new endpoint in v2.** Crashes and counters go to PostHog, which the
`posthog-insights` desk skill already reads to file de-duplicated GitHub issues. That
costs nothing on Cloudflare (bill rule: under $8/month) and needs no unauthenticated
write route. API-repo lane work is small: extend `posthog-insights` to group
`cli_crash` by fingerprint (one issue per fingerprint, a count and last-seen comment at
most once a day, label `cli-crash`), and three saved PostHog insights: installs per
day, version adoption, top crashes. A first-party `POST /api/v1/cli/events` (8 KB cap,
per-IP rate limit binding, schema validation, Analytics Engine) is deferred until
PostHog volume or blocked DNS makes it necessary.

**Privacy contract (tested, documented in README and `/docs`):**

- Never sent: keys (`sk-ar-v1-`, `ak_`, `rk_`), tokens, file contents or names,
  prompts, responses, model ids, repo names, usernames, hostnames, paths, env values.
- One redaction function guards every payload: `mask_secrets` plus home-dir and
  absolute-path stripping, 200-char cap on the panic message. A property test fuzzes
  key-shaped strings into argv, env, config and panic messages and asserts no payload
  matches `sk-ar-|ak_|rk_|/home/|/Users/|C:\\`.
- Identity: a random install id in `telemetry.json` (exists today), no hardware ids;
  `anyr telemetry reset` rotates it.
- Opt-out before any network call: `anyr telemetry off`, `ANYR_TELEMETRY=0`,
  `ANYR_NO_TELEMETRY=1` (existing), `DO_NOT_TRACK=1`, `telemetry: false`.
- **Off in CI** (existing, `src/telemetry.rs:164`). **On when non-TTY**: agents are the
  main way anyr is run, and excluding them hides most real failures.
- Notice: one line on the first interactive run and one line from the installer (the
  first thing a non-TTY-only user sees). This reverses `7f536e3`, which removed the
  notice; the README today also promises the subcommand is never sent. Both are
  **owner decision D2**. Until answered, only crash reports and the existing three
  pings ship; command counters wait.
- `anyr telemetry status` prints state and the exact next payload; `--dry-run` on it
  prints a sample of every event type.

Cost: no work before arg parsing except `panic::set_hook` (one pointer store).
Counters are written at process exit to a small file. Budget: at most 16 KB of binary,
measured by `scripts/bench.py` in the PR that adds it.

## 5. Release and quality

### 5.1 Platforms and artifacts

| Target | Today | v2 |
|---|---|---|
| linux x86_64, arm64 (glibc) | built | keep |
| linux x86_64, arm64 **musl** (static) | missing | add; installer picks it on Alpine or glibc older than the build host |
| darwin arm64, x86_64 | built, ad-hoc signed | keep |
| windows x86_64 | built, no native installer | add `install.ps1` at `anyrouter.dev/cli.ps1` |
| windows arm64 | missing | skip (x86_64 runs under emulation) |

`checksums.txt` stays; add GitHub artifact attestations (workflow permissions only).
Not worth doing now: Apple notarization and Authenticode (cost, certificates, and
curl/irm installs are not quarantined), winget and scoop (lag), cargo-dist. Homebrew
tap and npm `latest` are owner-gated and come last.

### 5.2 Versioning and release management (inside 0.1.x)

- Stable: release-please PR, merged only by the owner. Unchanged.
- Beta: `0.1.(x+1)-beta.<run>` on pushes to main, **only when `src/`, `Cargo.*`,
  `build.rs` or `setup.sh` changed** (paths filter; docs and plans stop cutting betas).
- Promote after smoke: the beta is created as a draft, `install-smoke` installs it on
  Linux and macOS and runs the smoke suite, then it is published. A failed smoke leaves
  no public beta.
- Coverage leaves the beta gate (it reruns the whole suite under llvm-cov); Linux
  x86_64 gets a plain nextest job, coverage runs nightly.

### 5.3 Smoke suite: `scripts/smoke.sh <binary> [--mock|--prod]`

Runs the **packaged** binary, never a cargo test build, with a fresh `ANYROUTER_HOME`.

| Tier | Runs | Checks |
|---|---|---|
| offline | every CI build leg, every install | `--version`, `--help`, `schema` parses as JSON, `claude --dry-run --json` with a fake key, bare `anyr` with stdin null exits 0 with no prompt, unknown command exits 2 with a JSON envelope, `telemetry status --dry-run` contains no key pattern |
| mock | CI Linux and macOS | a 100-line Python server replays fixtures: login `--key`, `whoami`, `keys list/create --if-missing`, `credits`, `logs`, `artifact publish`, 401 gives exit 4, 429 gives exit 5, 402 gives exit 8 |
| prod read-only | after publish and on the 6-hourly `install-live` job | with `ANYROUTER_E2E_API_KEY`: `whoami`, `models --json`, `credits`, `keys list`, `logs --limit 1`, `artifact list`. No writes, no paid calls |

### 5.4 `anyr report` and the `capture-bug` skill

They share one bundle builder with the crash reporter (`src/report.rs`): version,
channel, os, arch, install method, command name, exit code, error envelope, update
state, agent versions (`tool-versions.json`), breadcrumbs, crash file if any, all
through the one redaction function. Any non-zero exit writes `last-error.json`.

- `anyr report [--last] [--title T] [--json] [--file]`: prints the bundle as markdown.
  With `--file` and `gh` on PATH it searches `gh issue list --search <fingerprint>`
  and comments on the match or creates an issue labelled `captured`; without `gh` it
  prints a prefilled issue URL. It never files without `--file`.
- Skill `.agents/skills/capture-bug/SKILL.md` (also shipped in the anyrouter plugin):
  when `anyr` exits non-zero in a way the task did not expect, or prints something
  that contradicts `anyr schema`, run `anyr report --last --json`, add what you were
  doing in one sentence with no secrets, then `anyr report --last --file`. One report
  per fingerprint per session.

### 5.5 CI speed

CI is already fast (slowest leg 203 s). The plan is correctness, not speed: paths
filter, coverage off the gate, smoke in the build legs. sccache does not help a
fat-LTO single-codegen-unit build and is not adopted.

## 6. Size and startup workstream

Startup target (under 5 ms for common commands) is **already met** at 1.2 to 2.3 ms.
The work is: keep it there with a CI check (`bench.py` already times `--version` and
`--help`, `scripts/bench.py:79-80`; add `account --json` and `claude --dry-run`, fail
above 5 ms p50), and fix `config get` so it does no network unless `--verbose`.

Size, measured in Phase 1 (`cargo bloat --release --crates`, code only, KiB; raw
output in `../wt-cli-v2-bloat.txt`):

| Crate group | KiB |
|---|---:|
| `anyr_cli` (our code) | 1002.1 |
| `std` | 408.5 |
| rustls + ring + webpki | 450.3 |
| ureq | 62.9 |
| ratatui + crossterm + cassowary | 56.1 |
| tungstenite (plus `http`, `sha1`) | 27.3+ |
| serde_json | 25.1 |
| url + idna | 44.8 |

Result: **3,661,440 -> 3,536,472 bytes (3.37 MiB, -3.4%)** in `v0.1.44-beta.873`. The
whole cut is the ICU tables (`idna_adapter = "=1.0.0"`, -121,256 bytes; non-ASCII
hostnames in `base_url` must now be punycode).

**The 2.5 MiB target is not reachable without removing features, and I am closing
it.** TLS (450 KiB) is required, `std` is fixed, and every optional dependency is
small: dropping the whole TUI stack would save about 56 KiB of code, the relay's
WebSocket about 30. The only large lever left is our own 1 MiB of code, which is
features. Tried and rejected with numbers: gzip off (catalog download grows from
158 KB to 2.5 MB), logging compiled out (-2,112 bytes), unwind tables (0),
duplicate crates (none mergeable under the exact ratatui pin).

Decisions that follow:

- **ratatui stays.** It costs 56 KiB; the plain-picker rewrite is not worth it.
- Size work from here is the ratchet only: `LINUX_X86_64_BUDGET_BYTES` is now the
  measured size plus 2% (`scripts/bench.py:14`), and deleting commands under D1 is
  the one thing that would move the number further.
- `config get` off a terminal is local: p50 369 ms -> 1.66 ms (`--verbose` restores
  the account and credits lines).
- CI now fails if `--version`, `--help`, `account --json` or `claude --dry-run
  --json` exceed 5 ms p50.

## 7. Phased plan

One implementation lane at a time (host cap; the second lane is in use elsewhere).
Lanes are Opus in a `git worktree` of this repo; mechanical children use Sonnet or
Haiku. Heavy commands run serially under
`anyrouter/scripts/heavy.sh heavy -- env CARGO_BUILD_JOBS=2 cargo …`. Every push to
main is a beta, so each phase lands as small green commits. Risky diffs (updater,
installer, auth, telemetry redaction) get an independent Opus reviewer before push.

| Phase | Scope | Files owned | Acceptance |
|---|---|---|---|
| **0 Green main** | Fix the stale `setup.sh` assertion | `src/channel.rs` (test only) | `cargo nextest run channel::` passes; CI run on main is green; a new beta tag exists |
| **1 Measure and cut** (ships an installable build) | bloat report into section 6; ICU removal and other low-risk cuts; `config get` offline; size ratchet; startup check in `bench.py`; updater checks for launchers off a TTY | `Cargo.toml`, `Cargo.lock`, `src/cmd/config_tui.rs`, `src/autoupdate.rs`, `scripts/bench.py`, this file | size below 3,661,440 bytes with the number recorded; `config get` p50 under 5 ms; all tests green; beta installed on this host via `anyr update`, `.anyr.prev` kept, offline smoke exits 0 |
| **2 Contract** | typed registry, `anyr schema`, exits 6/7/8, `retryable`, `--if-missing`, `auth` and `credits` merges with hidden aliases, `agents` noun, `scripts/smoke.sh` offline + mock, `docs/agents.md` | `src/registry.rs`, `src/cmd/dispatch.rs`, `src/exit.rs`, `src/help.rs`, `src/parse.rs`, new `src/cmd/agents.rs`, `scripts/smoke.sh`, `tests/json_contract.rs`, `tests/schema.rs` | `anyr schema keys create \| jq '.flags[0].type'` prints a type; every `--json` output validates against its schema in `tests/json_contract.rs`; `echo \| anyr keys delete X` exits 6 with a `hint`; old names still work |
| **3 API coverage** | auth matrix first; `keys rotate`, `credits topup`, `stats`, then P2 rows | `src/cmd/keys.rs`, new `src/cmd/credits.rs`, `src/cmd/stats.rs`, `src/api.rs`, tests per command | each new command has a mock test and a row in the prod read-only smoke where it is read-only |
| **4 Report and telemetry** | panic hook, breadcrumbs, `src/report.rs`, `anyr report`, `anyr telemetry`, `cli_crash`, capture-bug skill, redaction property test; counters only after D2 | `src/telemetry.rs`, new `src/report.rs`, `src/main.rs`, `tests/telemetry.rs`, `.agents/skills/capture-bug/` | redaction fuzz test passes; a forced panic (`ANYR_TEST_PANIC=1`) leaves a crash file and the next run posts it to a local test endpoint; size delta at most 16 KB |
| **5 Release** | musl targets, `install.ps1`, attestations, draft-then-publish betas, paths filter, 30-minute beta age, post-swap health check, prod smoke in `install-live` | `.github/workflows/*`, `setup.sh`, new `install.ps1`, `src/upgrade.rs`, `tests/setup-sh.test.sh` | Alpine container install runs `anyr --version`; Windows runner installs with `install.ps1`; a beta with a failing smoke is never public; `gh attestation verify` passes on an asset |
| **6 API repo** (separate lane, that repo) | device-token returns a scoped management key; `posthog-insights` groups `cli_crash`; serve `cli.ps1`; public docs for the privacy contract | `api:packages/api-app/src/api/v1/auth/cli/**`, `api:.claude/skills/posthog-insights`, docs | route tests for the minted key and its scopes; independent review; `anyr login` then `anyr presets list` works with no env var |

Needs the owner:

| Item | Why |
|---|---|
| D1: remove `task`, `eval`, `delegate`, `onboard`, alias commands | standing rule against removing features unasked |
| D2: telemetry notice and command-name counters | reverses `7f536e3` and the README's "never which subcommand" promise |
| Merge each release-please PR | agents never merge them |
| Retag npm `@anyr/cli@latest` to the native build | owner-only; today `latest` is the old JS CLI |
| Homebrew tap repo and token | optional, last |
| Signing certificates (Apple Developer ID, Authenticode) | not requested; only if SmartScreen or Gatekeeper reports arrive |
| Confirm `ANYROUTER_E2E_API_KEY` may be used by the 6-hourly prod smoke | read-only, but it is a secret in CI |

## 8. Not worth doing

OS keychain storage; OpenTelemetry crates; a built-in `--jq`; cargo-dist migration;
notarization and Authenticode before anyone reports a block; winget, scoop and Windows
arm64; sccache; a startup-time project; a first-party telemetry endpoint before
PostHog proves insufficient; rewriting the parser (there is no clap: `src/parse.rs` is
373 hand-written lines).

## Decision log

- 2026-11-12: plan created. Startup target declared met from measurement. 2.5 MiB
  target left open until the Phase 1 bloat report.
- 2026-11-12: Phases 0 and 1 landed (`14dc15f`, `70ebac4`, `2664918`, `3440f0d`,
  `a6fd537`); `v0.1.44-beta.873` is green and installed on this host. 2.5 MiB target
  closed as unreachable without feature removal; ratatui kept. Two follow-ups go into
  Phase 5: `install-smoke` reads the latest release too early (failed twice, passed on
  rerun), and `staged_build_applies_on_the_next_tty_start_and_prints_notice` is flaky
  under full-suite load.
- 2026-11-13: Phase 2a landed (`03d662d`, `9970b71`, `56b8861`, `bc1edac`, `34dfd7b`,
  `c4a0884`, `cd3dc75`, `76dcc99`); `v0.1.44-beta.884` is green and installed on this
  host (3,574,360 bytes, inside the ratchet). Shipped: `anyr schema`, exits 6/7/8,
  `retryable`, `request_id`, `--if-missing`, `--if-exists`, `scripts/smoke.sh` offline
  and mock tiers on every build leg. Behaviour change: a missing `--yes` off a TTY now
  exits 6 (was 2) and HTTP 402 exits 8 (was 1). Left for Phase 2b: per-command
  `output` schemas, the `idempotent` field, the `auth`/`credits` merges and the
  `agents` noun. Follow-up: `--if-exists` treats any 404 as "already gone", including
  a wrong `--base-url`.
- 2026-11-13: D2 answered by the owner's telemetry request (relayed 2026-11-12): the
  one-time notice and command-name counters are wanted. Phase 4 runs next, ahead of
  2b and 3, and ships both; the README's "never which subcommand" line is rewritten
  in the same change. D1 (command removals) is still open.
- 2026-11-13: Phase 4 landed (`67c1fb4`, `12532d5`, `cb1bffa`, `386e9fe`, `d92d11a`);
  `v0.1.44-beta.901` is green and installed on this host. Shipped: `anyr telemetry
  status|on|off|reset`, the one-time notice, daily counters, the panic hook and
  `cli_crash`, `anyr report`, `last-error.json`, the `capture-bug` skill. Verified on
  the installed binary: with `ANYR_TELEMETRY=0` a run writes nothing to a fresh home.
  **Cost: +75,856 bytes (3,574,360 -> 3,650,216), 4.7x the 16 KB target in section
  4.6.** Size is reopened as the next phase: cut below 3,574,360 with no feature
  removed (telemetry code first, then our own generic and string bloat, then TLS and
  serde features), ratchet after each cut. Measured only, for a decision: nightly
  build-std and the bytes held by the D1 commands.
- 2026-11-13: Size phase landed (`218d340`, `8a8bf05`, `734dcf3`, `1181259`,
  `eb5e360`); `v0.1.44-beta.906` is green and installed on this host at **3,513,704
  bytes** (was 3,650,216; below the pre-telemetry 3,574,360; budget 3,579,931). The
  win was one shared sort replacing 25 compiled copies of std's driftsort (-96 KB)
  and help, onboard and completion text stored deflated (-36 KB). Telemetry itself
  only shrank 4 KB and still costs about 72 KB. Rejected with numbers: `opt-level="s"`
  (+287 KB), non-PIE (-155 KB, loses ASLR), RELR (-139 KB, needs glibc 2.36, breaks
  Ubuntu 22.04). TLS features cannot be trimmed without patching ureq 2.12.
  **Owner decisions opened:** D3 nightly `build-std` with `optimize_for_size`
  (-315 KB, to about 3.2 MB, at the cost of a pinned nightly toolchain for release
  builds; the immediate-abort variant, -547 KB, would disable the crash hook and is
  not proposed); D1 now has numbers: `task` -16.4 KB, `eval` -19.7 KB, `delegate`
  -1.2 KB, `onboard` -8.2 KB (-36.7 KB together). Floor without D1 or D3 is about
  3.5 MB: our code 991 KiB, TLS 450 KiB, std 410 KiB.
- 2026-11-13: Phase 3 (API coverage, P1 rows) starts next; Phase 5 (release
  platforms) follows; 2b after that.
- 2026-11-13: Phase 3 (P1) landed (`2daae9b` keys rotate, `26b86fc` credits balance
  and history, `f902655` stats, `ebd4538`, `679ab94`); `v0.1.44-beta.923` is green and
  installed on this host at 3,530,360 bytes (+16,656, inside the budget). Auth matrix
  result: an `sk-ar` key reaches none of the new routes. `keys rotate`/`reveal` and
  the `stats` reports need an `ak_` key (write:llm-keys, read:analytics);
  `credits/purchase`, `billing/subscription`, `alerts/count` and `logs/refusals` are
  browser-session only, so **`credits topup` was not built**. On this host `anyr
  stats` exits 4 because login mints no management key. Phase 6 (API repo) is
  therefore the unblocker and gains scope: device login returns a scoped `ak_` key,
  and `credits/purchase` plus the three session-only read routes accept `ak_`.
  It needs a lane in the anyrouter repo and an independent auth review.
- 2026-11-13: Phase 5 (release platforms) starts next on the CLI lane.
- 2026-11-13: Phase 5 landed (`9a126b6`, `4c6a64a`, `4aff5a1`, `22e46e3`, `24f1917`,
  `7d8976e`, `031de8b`, `5eeed6b`, `46e027c`, `3da7f45`, `b2166f0`);
  `v0.1.44-beta.940` is green and installed on this host (3,535,632 bytes; its
  attestation verifies). Shipped: static musl builds for x86_64 and arm64,
  `install.ps1`, artifact attestations on every asset, install-smoke on Ubuntu, macOS,
  Windows and Alpine pinned to the tag just published, betas only when product files
  change, coverage off the beta gate, updater pre-swap and post-swap health checks
  with a bad-version record, and a 30-minute minimum age for background beta checks.
  Finding: the gnu builds need **glibc 2.39**, so Debian 12, Ubuntu 22.04 and RHEL 9
  could never run them; setup.sh now gives those systems the musl build. The
  `staged_build…` flake was the PTY test harness, fixed. Draft-then-publish betas
  dropped as unnecessary. Open: serve `install.ps1` at anyrouter.dev/cli.ps1 (API
  repo); stable installs on Alpine fall back to beta until a stable release carries
  musl assets (next release-please merge); the npm wrapper still picks gnu on musl.
- 2026-11-13: Phase 2b starts next, additive only: `agents` noun, `auth` account
  verbs, per-command output schemas, HUD prints the command equivalent. No command is
  hidden or removed while D1 is open.
- 2026-11-13: Phase 2b landed (`d756aff`, `7a3d779`, `6167819`, `3543204`, `9ce55ee`,
  `e3c619d`, `8c478bb`, `cf970f2`); `v0.1.44-beta.960` is green and installed on this
  host at 3,561,144 bytes (+25,512, 512 bytes over this phase's 25 KB cap, inside the
  3,579,931 budget). Shipped: `anyr agents list|get|set|unset|install`, `--key-stdin`
  on `login` and `agents set`, `auth list|add|rename|remove|status`, the HUD prints
  the equivalent command on exit, `idempotent` and `output` in `anyr schema` (29
  command paths have an output schema; API pass-through commands are marked as
  such), and `tests/launcher_noninteractive.rs` walks the whole launcher without a
  TTY. `agents list` reports `last: bool`, not a timestamp (none is stored).
- 2026-11-13: **CLI-repo work in this plan is complete except what is gated.** Left:
  D1 (remove or hide `task`, `eval`, `delegate`, `onboard`; -36.7 KB), D3 (nightly
  build-std; -315 KB), Phase 6 in the API repo (login mints a scoped `ak_` key;
  purchase, billing, alerts and refusals accept it; serve `cli.ps1`; `posthog-insights`
  groups `cli_crash`), the stable release (owner merges the release-please PR), and
  npm `latest`. Small follow-ups: the npm wrapper picks gnu on musl; `--if-exists`
  treats any 404 as gone; `--from`/`--to` completion suggests agent names; three
  ~1 KB size trims the 2b lane listed.

