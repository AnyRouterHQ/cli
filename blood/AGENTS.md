# AGENTS.md (anyr in Blood)

A second implementation of the AnyRouter CLI, in [Blood](https://github.com/anomalyco/blood) 0.0.23.
The Rust crate in `../src` is the shipping CLI and the reference: same arguments, same bytes on
stdout and stderr, same exit codes, same files on disk. When the two differ, Blood is wrong.

## Read first

- `~/.blood/default/share/skill/SKILL.md` (all of it), then grep, never read whole:
  `references/{language,errors,traps}.md`, `std.sig` (std signatures), `pkg.sig` (package signatures).
- `net.blood` shows the house style: `needs { std.sys.Host }` on anything that touches the machine,
  one error type per module, `try/catch` that names each failure, linear values closed with `defer`.

## Layout

- `../src/a/b.rs` ports to `a/b.blood`, namespace `anyr.a.b`. Keep function names, so a reader can
  compare the two side by side. Rust test-only and wasm-only code is not ported.
- A command failure is `fails { anyr.exit.Fail }` (`Fail { code, message, request_id }`), printed once
  by the dispatcher. Where Rust tags a string with `exit::tag`, call `anyr.exit.tag(code, message)`;
  `{USAGE}…` is `anyr.exit.usage(…)` or `anyr.cmd.dispatch.hint(…)`; a plain `Err` is `anyr.exit.err(…)`.
- One file per command in `cmd/`. A command that is not ported yet exits 1 with
  `anyr <cmd>: not in the Blood build yet` on stderr. Never fake a result.
- Text shared with Rust (help, prompts, skills, schemas) stays in `../assets` and `../docs/agents.md`.
  `gen-assets.py` writes it to `assets_gen.blood`; never paste it into a source file.
- Unit tests go in `<name>_tests.blood` beside the file. Port a Rust unit test when it pins a rule
  that the integration suite does not reach.

## Who owns what

- `cmd/<name>.blood` (and `chat.blood`, `relay/`, `sandbox/`, `launcher/`, `upgrade.blood`, `api.blood`,
  `publish.blood`, `artifact.blood`, `onboard.blood`): one porter each. Replace the stub body and keep the
  signature: `dispatch` already calls it. Add files under your own directory freely.
- Everything else is shared base. `cmd/dispatch.blood` already holds every command, alias and flag, and
  `registry.blood` / `completion.blood` / `help.blood` already match Rust, so porting a command does not
  touch them.

## Shared helpers (use these, do not write your own)

| Rust | Blood |
|---|---|
| `http::*` | `anyr.http.http_get(url, key)`, `http_post`, `http_delete`, … all return `Reply { status, headers, body, request_id }`; any status is a reply. `r.is_success()`, `r.fail(code, msg)`, `r.status_error()` |
| `http_post_stream_headers` | returns `Streamed`; destructure it and `match move body { .Live(stream) => …  .Read(bytes) => … }` |
| `api::{context, get, send, rows, list, show, query, encode, confirm, require_yes_off_tty, absent_ok, management_ctx, read_stdin, read_file_capped}` | same names in `anyr.api` (`Ctx.need_key()` is `ctx.key()`); compile-checked, few callers yet |
| `cmd::view::{print_json, print_table, parse_limit, text, local_time}` | `anyr.cmd.view` |
| `config::*`, `key::*` | `anyr.config` (`path_for(parsed)`, `load_config`, `write_config`), `anyr.key` (`resolve_api_key`, `resolve_base_url`, `resolve_launch_key`, `config_for_credential`, `mask_api_key`) |
| `serde_json::Value`, `json!` | `std.json.Value` with `anyr.json` (`parse`, `object`, `s/b/n/f`, `at`, `str_at`, `compact`, `pretty`, `with`) |
| `println!`, `print!`, `eprintln!` | `anyr.out.line`, `anyr.out.text`, `std.sys.Stdio.eprintln` |
| `term::*` | `anyr.term` (`dim/accent/ok/warn/err`, `confirm`, `prompt`, `is_interactive`, `label_rows`, `width`) |
| `std::env::var` | `anyr.env(name)` |
| `cmd::auth::profiles_json`, `cmd::models::{flag_agent, known_agent, save_agent_account}` | already real, inside those stubs |
| `civil`, `identity`, `launch_cache::write_json` | `anyr.civil`, `anyr.identity`, `anyr.launch_cache` |

There is no spinner and no TUI. Where Rust starts a `Spinner`, print its message with `anyr.out.line`,
which is what Rust does when stdout is not a terminal.

Rust modules under `cmd/` that have no file here yet, with their Rust callers (one porter creates each,
so agree who before writing): `settings` (report, agents, launch, config_status, models, menu, launcher),
`catalog` and `model_picker` (models), `key_audit` (auth, login, keys), `key_scope` (keys), `mcp_tools`
(mcp), `config_file` (config_status, menu). Also not started: `install`, `claude_settings`,
`mcp_wiring`, `preflight`, `demo`.

## State

Rust's thread-locals and statics (`--json` errors, `--no-input`, the invoked binary name and args) live in
one stateful service, `anyr.state.Session` (`state.blood`). There is no other global state and no `Ctx`
argument. A function that prints, reads the environment or touches files says `needs { anyr.Cli }`, the one
bundle `main` provides. Read the environment with `anyr.env(name)`, never through a passed-in map.

- The request id of a failed call is not state: it rides on `anyr.exit.Fail.request_id`.
- A thread cannot use a stateful service, `std.sys.Env` or `std.sys.Tty`. Code that runs on a thread takes
  what it needs as arguments and returns its result; only the caller prints.

## Checks

```sh
export PATH="$HOME/.blood/bin:$PATH"
python3 gen-assets.py                              # after ../assets, ../docs/agents.md or the version changes
blood check && blood lint && blood test            # in blood/
blood build -o ../target/blood/anyr                # release build
python3 ../compare/run.py test blood --only keys   # the Rust integration tests, on the Blood binary
```

The integration suite in `../tests` is the spec. Never edit a test to make Blood pass.

## Traps

- `blood build -o <dir>` fails with errno 21: give a file path.
- `try { f() } catch` only catches a failure raised with `?`: write `f()?` inside the block, or `f() ?? fallback`.
- `if try f() is .Ok(x)` leaves `x` unbound: `let r: std.Result<T, E> = try f()` first, then `if r is .Ok(x)`.
- `match` and `is` cannot bind `mut`; move out with `match move v`, then rebind.
- `.None` with no expected type: annotate the binding (`let x: Option<str> = match …`); `Option.None` alone may not do.
- A read parameter stored or returned needs `.clone()`, including `opt ?? fallback` on a borrowed `opt`.
- `??` does not chain two Options (it wants the inner type): use `if a.is_some() { a } else { b }`.
- A `mut` parameter needs `mut x` at the call; `move` into a read parameter is refused.
- `trim()` and slices are views of the string: copy with `"${s[..n]}"`.
- In a string literal `$` is one `# AGENTS.md (anyr in Blood)

A second implementation of the AnyRouter CLI, in [Blood](https://github.com/anomalyco/blood) 0.0.23.
The Rust crate in `../src` is the shipping CLI and the reference: same arguments, same bytes on
stdout and stderr, same exit codes, same files on disk. When the two differ, Blood is wrong.

## Read first

- `~/.blood/default/share/skill/SKILL.md` (all of it), then grep, never read whole:
  `references/{language,errors,traps}.md`, `std.sig` (std signatures), `pkg.sig` (package signatures).
- `net.blood` shows the house style: `needs { std.sys.Host }` on anything that touches the machine,
  one error type per module, `try/catch` that names each failure, linear values closed with `defer`.

## Layout

- `../src/a/b.rs` ports to `a/b.blood`, namespace `anyr.a.b`. Keep function names, so a reader can
  compare the two side by side. Rust test-only and wasm-only code is not ported.
- A command failure is `fails { anyr.exit.Fail }` (`Fail { code, message, request_id }`), printed once
  by the dispatcher. Where Rust tags a string with `exit::tag`, call `anyr.exit.tag(code, message)`;
  `{USAGE}…` is `anyr.exit.usage(…)` or `anyr.cmd.dispatch.hint(…)`; a plain `Err` is `anyr.exit.err(…)`.
- One file per command in `cmd/`. A command that is not ported yet exits 1 with
  `anyr <cmd>: not in the Blood build yet` on stderr. Never fake a result.
- Text shared with Rust (help, prompts, skills, schemas) stays in `../assets` and `../docs/agents.md`.
  `gen-assets.py` writes it to `assets_gen.blood`; never paste it into a source file.
- Unit tests go in `<name>_tests.blood` beside the file. Port a Rust unit test when it pins a rule
  that the integration suite does not reach.

## Who owns what

- `cmd/<name>.blood` (and `chat.blood`, `relay/`, `sandbox/`, `launcher/`, `upgrade.blood`, `api.blood`,
  `publish.blood`, `artifact.blood`, `onboard.blood`): one porter each. Replace the stub body and keep the
  signature: `dispatch` already calls it. Add files under your own directory freely.
- Everything else is shared base. `cmd/dispatch.blood` already holds every command, alias and flag, and
  `registry.blood` / `completion.blood` / `help.blood` already match Rust, so porting a command does not
  touch them.

## Shared helpers (use these, do not write your own)

| Rust | Blood |
|---|---|
| `http::*` | `anyr.http.http_get(url, key)`, `http_post`, `http_delete`, … all return `Reply { status, headers, body, request_id }`; any status is a reply. `r.is_success()`, `r.fail(code, msg)`, `r.status_error()` |
| `http_post_stream_headers` | returns `Streamed`; destructure it and `match move body { .Live(stream) => …  .Read(bytes) => … }` |
| `api::{context, get, send, rows, list, show, query, encode, confirm, require_yes_off_tty, absent_ok, management_ctx, read_stdin, read_file_capped}` | same names in `anyr.api` (`Ctx.need_key()` is `ctx.key()`); compile-checked, few callers yet |
| `cmd::view::{print_json, print_table, parse_limit, text, local_time}` | `anyr.cmd.view` |
| `config::*`, `key::*` | `anyr.config` (`path_for(parsed)`, `load_config`, `write_config`), `anyr.key` (`resolve_api_key`, `resolve_base_url`, `resolve_launch_key`, `config_for_credential`, `mask_api_key`) |
| `serde_json::Value`, `json!` | `std.json.Value` with `anyr.json` (`parse`, `object`, `s/b/n/f`, `at`, `str_at`, `compact`, `pretty`, `with`) |
| `println!`, `print!`, `eprintln!` | `anyr.out.line`, `anyr.out.text`, `std.sys.Stdio.eprintln` |
| `term::*` | `anyr.term` (`dim/accent/ok/warn/err`, `confirm`, `prompt`, `is_interactive`, `label_rows`, `width`) |
| `std::env::var` | `anyr.env(name)` |
| `cmd::auth::profiles_json`, `cmd::models::{flag_agent, known_agent, save_agent_account}` | already real, inside those stubs |
| `civil`, `identity`, `launch_cache::write_json` | `anyr.civil`, `anyr.identity`, `anyr.launch_cache` |

There is no spinner and no TUI. Where Rust starts a `Spinner`, print its message with `anyr.out.line`,
which is what Rust does when stdout is not a terminal.

Rust modules under `cmd/` that have no file here yet, with their Rust callers (one porter creates each,
so agree who before writing): `settings` (report, agents, launch, config_status, models, menu, launcher),
`catalog` and `model_picker` (models), `key_audit` (auth, login, keys), `key_scope` (keys), `mcp_tools`
(mcp), `config_file` (config_status, menu). Also not started: `install`, `claude_settings`,
`mcp_wiring`, `preflight`, `demo`.

## State

Rust's thread-locals and statics (`--json` errors, `--no-input`, the invoked binary name and args) live in
one stateful service, `anyr.state.Session` (`state.blood`). There is no other global state and no `Ctx`
argument. A function that prints, reads the environment or touches files says `needs { anyr.Cli }`, the one
bundle `main` provides. Read the environment with `anyr.env(name)`, never through a passed-in map.

- The request id of a failed call is not state: it rides on `anyr.exit.Fail.request_id`.
- A thread cannot use a stateful service, `std.sys.Env` or `std.sys.Tty`. Code that runs on a thread takes
  what it needs as arguments and returns its result; only the caller prints.

## Checks

```sh
export PATH="$HOME/.blood/bin:$PATH"
python3 gen-assets.py                              # after ../assets, ../docs/agents.md or the version changes
blood check && blood lint && blood test            # in blood/
blood build -o ../target/blood/anyr                # release build
python3 ../compare/run.py test blood --only keys   # the Rust integration tests, on the Blood binary
```

The integration suite in `../tests` is the spec. Never edit a test to make Blood pass.

, so `"$amount"` prints `$amount`: build "`# AGENTS.md (anyr in Blood)

A second implementation of the AnyRouter CLI, in [Blood](https://github.com/anomalyco/blood) 0.0.23.
The Rust crate in `../src` is the shipping CLI and the reference: same arguments, same bytes on
stdout and stderr, same exit codes, same files on disk. When the two differ, Blood is wrong.

## Read first

- `~/.blood/default/share/skill/SKILL.md` (all of it), then grep, never read whole:
  `references/{language,errors,traps}.md`, `std.sig` (std signatures), `pkg.sig` (package signatures).
- `net.blood` shows the house style: `needs { std.sys.Host }` on anything that touches the machine,
  one error type per module, `try/catch` that names each failure, linear values closed with `defer`.

## Layout

- `../src/a/b.rs` ports to `a/b.blood`, namespace `anyr.a.b`. Keep function names, so a reader can
  compare the two side by side. Rust test-only and wasm-only code is not ported.
- A command failure is `fails { anyr.exit.Fail }` (`Fail { code, message, request_id }`), printed once
  by the dispatcher. Where Rust tags a string with `exit::tag`, call `anyr.exit.tag(code, message)`;
  `{USAGE}…` is `anyr.exit.usage(…)` or `anyr.cmd.dispatch.hint(…)`; a plain `Err` is `anyr.exit.err(…)`.
- One file per command in `cmd/`. A command that is not ported yet exits 1 with
  `anyr <cmd>: not in the Blood build yet` on stderr. Never fake a result.
- Text shared with Rust (help, prompts, skills, schemas) stays in `../assets` and `../docs/agents.md`.
  `gen-assets.py` writes it to `assets_gen.blood`; never paste it into a source file.
- Unit tests go in `<name>_tests.blood` beside the file. Port a Rust unit test when it pins a rule
  that the integration suite does not reach.

## Who owns what

- `cmd/<name>.blood` (and `chat.blood`, `relay/`, `sandbox/`, `launcher/`, `upgrade.blood`, `api.blood`,
  `publish.blood`, `artifact.blood`, `onboard.blood`): one porter each. Replace the stub body and keep the
  signature: `dispatch` already calls it. Add files under your own directory freely.
- Everything else is shared base. `cmd/dispatch.blood` already holds every command, alias and flag, and
  `registry.blood` / `completion.blood` / `help.blood` already match Rust, so porting a command does not
  touch them.

## Shared helpers (use these, do not write your own)

| Rust | Blood |
|---|---|
| `http::*` | `anyr.http.http_get(url, key)`, `http_post`, `http_delete`, … all return `Reply { status, headers, body, request_id }`; any status is a reply. `r.is_success()`, `r.fail(code, msg)`, `r.status_error()` |
| `http_post_stream_headers` | returns `Streamed`; destructure it and `match move body { .Live(stream) => …  .Read(bytes) => … }` |
| `api::{context, get, send, rows, list, show, query, encode, confirm, require_yes_off_tty, absent_ok, management_ctx, read_stdin, read_file_capped}` | same names in `anyr.api` (`Ctx.need_key()` is `ctx.key()`); compile-checked, few callers yet |
| `cmd::view::{print_json, print_table, parse_limit, text, local_time}` | `anyr.cmd.view` |
| `config::*`, `key::*` | `anyr.config` (`path_for(parsed)`, `load_config`, `write_config`), `anyr.key` (`resolve_api_key`, `resolve_base_url`, `resolve_launch_key`, `config_for_credential`, `mask_api_key`) |
| `serde_json::Value`, `json!` | `std.json.Value` with `anyr.json` (`parse`, `object`, `s/b/n/f`, `at`, `str_at`, `compact`, `pretty`, `with`) |
| `println!`, `print!`, `eprintln!` | `anyr.out.line`, `anyr.out.text`, `std.sys.Stdio.eprintln` |
| `term::*` | `anyr.term` (`dim/accent/ok/warn/err`, `confirm`, `prompt`, `is_interactive`, `label_rows`, `width`) |
| `std::env::var` | `anyr.env(name)` |
| `cmd::auth::profiles_json`, `cmd::models::{flag_agent, known_agent, save_agent_account}` | already real, inside those stubs |
| `civil`, `identity`, `launch_cache::write_json` | `anyr.civil`, `anyr.identity`, `anyr.launch_cache` |

There is no spinner and no TUI. Where Rust starts a `Spinner`, print its message with `anyr.out.line`,
which is what Rust does when stdout is not a terminal.

Rust modules under `cmd/` that have no file here yet, with their Rust callers (one porter creates each,
so agree who before writing): `settings` (report, agents, launch, config_status, models, menu, launcher),
`catalog` and `model_picker` (models), `key_audit` (auth, login, keys), `key_scope` (keys), `mcp_tools`
(mcp), `config_file` (config_status, menu). Also not started: `install`, `claude_settings`,
`mcp_wiring`, `preflight`, `demo`.

## State

Rust's thread-locals and statics (`--json` errors, `--no-input`, the invoked binary name and args) live in
one stateful service, `anyr.state.Session` (`state.blood`). There is no other global state and no `Ctx`
argument. A function that prints, reads the environment or touches files says `needs { anyr.Cli }`, the one
bundle `main` provides. Read the environment with `anyr.env(name)`, never through a passed-in map.

- The request id of a failed call is not state: it rides on `anyr.exit.Fail.request_id`.
- A thread cannot use a stateful service, `std.sys.Env` or `std.sys.Tty`. Code that runs on a thread takes
  what it needs as arguments and returns its result; only the caller prints.

## Checks

```sh
export PATH="$HOME/.blood/bin:$PATH"
python3 gen-assets.py                              # after ../assets, ../docs/agents.md or the version changes
blood check && blood lint && blood test            # in blood/
blood build -o ../target/blood/anyr                # release build
python3 ../compare/run.py test blood --only keys   # the Rust integration tests, on the Blood binary
```

The integration suite in `../tests` is the spec. Never edit a test to make Blood pass.

 + value" with `push`.
- `\u{7f}` in a normal literal is the real control character.
- No char type: `for c in std.text.chars(s)`, `std.text.char_count(s)`, `s.byte(i)`, `out.push_char(c)`.
- Upper and lower case are `s.upper()` / `s.lower()` (ASCII folding: `std.text.ascii_lower_str`, `eq_ignore_ascii_case`).
- `Map` has `contains`, not `contains_key`; sorted maps are `std.BTreeMap` (`get_cloned`, `keys_cloned`).
- No `u64.min` (`std.num.min`), no `Vec.as_slice`/`extend_from_slice` (`view_of()`, `append_copy`), no `Option.or`.
- A literal array has no `.contains`: `anyr.one_of(x, ["a", "b"])`. Iterate a `buf` with `std.buf.view_of(items)`.
- A pattern names every field: `.List(_)`; struct variants take braces: `.Object { keys, values }`.
- A test that prints needs `provide { std.sys.Host } { … }`.
- `std.os.Fd` is linear: do the fallible work before opening it, or `defer { std.sys.Fs.close_quiet(fd) }` right after.

## Rules

- Never run a Blood build of `anyr` against the real home: always set `ANYROUTER_HOME` to a temp
  directory, plus `ANYR_NO_UPDATE=1` and `ANYR_TELEMETRY=0`. The config file holds real keys.
- Never print a full `sk-ar-v1-…` key or `rk_…` token.
- `~/.anyrouter/config.yaml` is shared with two other CLIs. Port `../src/config.rs` line by line; do not
  round-trip the file through `pkg/yaml`, which would drop comments and unknown keys.
- Blood's TLS and cryptography are unaudited, so this build is opt-in and experimental. Say so
  wherever it is offered.
- `feat(blood):`, `fix(blood):`, `perf(blood):` commits. Stage exact paths.
