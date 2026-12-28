# AGENTS.md (anyr in Blood)

A second implementation of the AnyRouter CLI, in [Blood](https://github.com/anomalyco/blood) 0.0.25.
The Rust crate in `../src` is the shipping CLI and the reference: same arguments, same bytes on
stdout and stderr, same exit codes, same files on disk. When the two differ, Blood is wrong.

## Read first

- `~/.blood/default/share/skill/SKILL.md` (all of it), then grep, never read whole:
  `references/{language,errors,traps}.md`, `std.sig` (std signatures), `pkg.sig` (package signatures).
- `wire.blood` shows the house style: `needs { std.sys.Host }` on anything that touches the machine,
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
| `http_post_stream_headers` | returns `Streamed`; take it with `anyr.http.split_streamed`, read `next_chunk()` until `.None`, and close the stream on every path |
| `api::{context, get, send, rows, list, show, query, encode, confirm, require_yes_off_tty, absent_ok, management_ctx, read_stdin, read_file_capped}` | same names in `anyr.api` (`Ctx.need_key()` is `ctx.key()`); compile-checked, few callers yet |
| `cmd::view::{print_json, print_table, parse_limit, text, local_time}` | `anyr.cmd.view` |
| `config::*`, `key::*` | `anyr.config` (`path_for(parsed)`, `load_config`, `write_config`), `anyr.key` (`resolve_api_key`, `resolve_base_url`, `resolve_launch_key`, `config_for_credential`, `mask_api_key`) |
| `serde_json::Value`, `json!` | `std.json.Value` with `anyr.json` (`parse`, `object`, `s/b/n/f`, `at`, `str_at`, `compact`, `pretty`, `with`) |
| `println!`, `print!`, `eprintln!` | `anyr.out.line`, `anyr.out.text`, `std.sys.Stdio.eprintln` |
| `term::*` | `anyr.term` (`dim/accent/ok/warn/err`, `confirm`, `prompt`, `is_interactive`, `label_rows`, `width`) |
| `std::env::var` | `anyr.env(name)` |
| `cmd::auth::profiles_json`, `cmd::models::{flag_agent, known_agent, save_agent_account}` | already real, inside those stubs |
| `civil`, `identity`, `launch_cache::write_json` | `anyr.civil`, `anyr.identity`, `anyr.launch_cache` |
| a row field as a table cell, serde's parse error text | `anyr.cmd.cells`, `anyr.cmd.serde_error.message` |

`src/spinner.rs` has one user, `anyr update`: `upgrade.blood` draws it, with a forked task turning the glyph
while the download runs. The pickers are in `tui/` (`anyr.tui.pick`,
`pick_with_header`, `pick_from`), the launcher in `launcher/` (pure model and view, two drivers) with
its effects in `cmd/menu`.

## Lanes and cross-lane calls

- **API**: `api`, `models`, `keys`, `byok`, `presets`, `logs`, `stats`, `transactions`, `generation`, `pool`,
  `embed`, `extract`, `eval`, `decision`, `prompt`, `task`; creates `cmd/catalog`, `cmd/model_picker`,
  `cmd/key_scope`.
- **Launch**: `launch`, `agents`, `mcp`, `spawn.blood`, `registry`, `install.blood`, `claude_settings.blood`,
  `cmd/mcp_tools`, `mcp_wiring`, `preflight`, `team`.
- **Launcher**: the TUI, `login`, `auth`, `menu`, `config`, `auth.blood`, `cmd/settings`, `cmd/config_file`,
  `offer_revoke_previous` in `cmd/key_audit`.
- **Chat**: `chat`, `artifact`, `publish`, `telemetry`, `report`, `crash`. **Relay**: `relay/`, `sandbox/`, `upgrade`,
  `channel`.

Cross-lane calls that are still interface only (they fail "not in the Blood build yet"): the owner fills the
body and keeps the signature. `cmd/login::persist_login` (launch, t3). The picker's data is ready in
`cmd/models` (`models_for_picker`, `pick_ids`, `slot_title`, …; it loads in the foreground, so a caller
that must not wait runs it late; `cmd/model_picker::pick_model` does).
Already real, do not write again: `cmd/key_audit` (login, keys), `cmd/keys::set_agent_key`,
`cmd/decision::{is_systemone_model, chat_model_error}`, `cmd/models::{apply_claude_alias_flags, gateway_host,
APPLE_MODEL_ID}`, `cmd/dispatch::{tool_command_for, persist_tool_command, catalog_lookup_enabled}`.

Work in your own `git worktree`: `target/` and a half-written file are shared inside one checkout. To run the
integration tests faster, build them once and reuse them:
`python3 compare/run.py prepare --out <dir>`, then `python3 compare/run.py test blood --exes <dir> --only keys`
(add `--bin <path>` for a binary elsewhere).

## Traps

- `git stash` is shared by every worktree: after a `git stash -q` with nothing to save, `git stash pop` pops someone else's. Commit first, then `git pull --rebase`.
- `try` around a call that fails with two types is rejected: catch both in a `try {…} catch` block.

- `std.sys.IoChild` is linear: every path must end in `close_exit` or `abort`, so `try` the write and branch, never `?` it.
- `port.to_u16()` and `code.to_u64()` return the number, not an `Option`: no `?` or `??` on them.
- `blood build -o <dir>` fails with errno 21: give a file path.
- `try { f() } catch` only catches a failure raised with `?`: write `f()?` inside the block, or `f() ?? fallback`.
- `if try f() is .Ok(x)` leaves `x` unbound: `let r: std.Result<T, E> = try f()` first, then `if r is .Ok(x)`.
- `match` and `is` cannot bind `mut`; move out with `match move v`, then rebind.
- `.None` with no expected type: annotate the binding (`let x: Option<str> = match …`); `Option.None` alone may not do.
- A read parameter stored or returned needs `.clone()`, including `opt ?? fallback` on a borrowed `opt`.
- `??` does not chain two Options (it wants the inner type): use `if a.is_some() { a } else { b }`.
- A `mut` parameter needs `mut x` at the call; `move` into a read parameter is refused.
- `trim()` and slices are views of the string: copy with `"${s[..n]}"`.
- In a string literal `$$` is one `$`, so `"$$amount"` prints `$amount`: build "`$` + value" with `push`.
- `\u{7f}` in a normal literal is the real control character.
- No char type: `for c in std.text.chars(s)`, `std.text.char_count(s)`, `s.byte(i)`, `out.push_char(c)`.
- Upper and lower case are `s.upper()` / `s.lower()` (ASCII folding: `std.text.ascii_lower_str`, `eq_ignore_ascii_case`).
- `Map` has `contains`, not `contains_key`; sorted maps are `std.BTreeMap` (`get_cloned`, `keys_cloned`).
- No `u64.min` (`std.num.min`), no `Vec.as_slice`/`extend_from_slice` (`view_of()`, `append_copy`), no `Option.or`.
- A literal array has no `.contains`: `anyr.one_of(x, ["a", "b"])`. Iterate a `buf` with `std.buf.view_of(items)`.
- A pattern names every field: `.List(_)`; struct variants take braces: `.Object { keys, values }`.
- Rebuilding a `Fail`: carry `request_id` over, or the `--json` error loses it.
- `catch` takes no `e @ Type` pattern: with one failure type in the block, write `e => …`.
- JavaScript or shell that writes these files must insert literally: `$$` and `$`` are special in replace strings.
- A test that prints needs `provide { std.sys.Host } { … }`.
- `std.sys.Tty.raw_mode` discards unread input (TCSETSF): read what is pending on stdin first (`chat/repl.blood`).
- A `linear struct` cannot be taken apart outside its namespace: ask the owner for a function (`anyr.http.split_streamed`).
- A non-ASCII or `'\''` char literal assigned to a `std.text.Char` types as `u32`: write `std.text.Char(0x2019)`.
- `std.bytes.of_str` already returns `Vec<u8>`; `std.bytes.Bytes.into_vec(move b)` for a buffer.
- `std.sys.IoChild.detach` returns a `Result` holding the linear child: abort it in the `.Err` arm.
- A telemetry-capable build in `target/blood/` must count as a dev run, or test runs ping PostHog.
- `std.sys.Fs.write` and `std.sys.write_text` put a new file in place of the old one (its mode and links are lost) and wait for the disk twice. Use `anyr.lu.write_file` where Rust calls `fs::write`.
- `std.sys.Fs.stat` describes a link itself, not what it points to: use `anyr.lu.metadata`, `is_file` and `is_dir` where Rust calls `fs::metadata`.
- `std.sys.Fs.remove` also removes an empty directory. Where Rust calls `remove_file`, use `std.os.unlink_quiet`.
- `"$x"` of an f64 prints `3.0` and `1e-7` where Rust prints `3` and `0.0000001`: use `anyr.cmd.catalog.float_text`.
- `std.os.Fd` is linear: do the fallible work before opening it, or `defer { std.sys.Fs.close_quiet(fd) }` right after.
- `std.tasks.run_workers` refuses `http.Tls` (not Shareable): `fork` inside `scope` takes it, and a worker cannot use `anyr.Cli`.
- `blood check` can pass while `blood build` fails (`bad_callback` on a recursive function that forks): build before trusting it.
- Requests go over `anyr.wire` (our HTTP/1.1 over std sockets and `http.Tls`), not `http.send`: std's client refuses a status line without a reason and bare LF lines, and hides a reply that was cut. `anyr.url` reads base URLs. Only the relay's websocket is std's. A `cancel` token in `anyr.http.Call` stops a request at its next wait.
- Never print a base URL as it came: `anyr.url.redact` drops its password.
- A linear value cannot be a `BTreeMap` value or an enum payload you drop: to cancel a worker, share a set of live ids and let the worker cancel its own `std.tasks.scope_token()`.
- A forked worker cannot `need { std.sys.Host }` (not shareable): list `anyr.http.Online`.
- `anyr update` installs only `anyr-blood-<os>-<arch>` files, never the Rust names; the shared tests ask `tests/common` for the right name. Blood stages beside the binary as `.anyr.blood-*`, so a Rust `anyr` never installs a Blood build.
- `std.sys.Fs.lock_path` / `try_lock_path` lock a sibling `.<name>.lock`, not the file: to share a lock with the Rust build, open the file and `std.sys.Fs.lock` the fd.
- `run_capture_batch` cuts output at 128 MB: check `truncated`, or have the child write a file.

- `std.os.args()` has no program name: put it first before `std.sys.exec_replace`, or the new image loses an argument.
- `std.sys.Fs.lock_path` locks a sibling file. To share a lock with Rust, use `anyr.lu.lock_file` (flock on the file).
- `fork { f(x) }` borrows `x`: make a task's own copy inside the block, `fork { f(copy_env(env)) }`.
- The running program is `std.sys.Process.self_path()`, the host name `std.sys.Env.hostname()`; never read `/proc`.
- A trap exits 101 and has no hook. `crash_shim.c` takes over `dprintf` and `_exit` at link time so `crash.blood`
  can report it. A new thread that makes HTTP requests must list `anyr.crash.Shim` in its `needs` (breadcrumbs).
- `fork { f(x) }` in a loop cannot keep a loop local past the scope: declare a channel outside the `scope`, send the work, and let the thread `try_recv` it. A channel is linear: `std.sync.Channel.release(move ch)` after the scope.
- There are no loop labels (`'outer:` reads as a broken char literal): use a flag.
- Raw mode goes through `anyr.tui.raw_on` / `raw_off` (`std.os.term_exit_*`), which restores the terminal on return, signal and trap. A `test` block cannot have `needs`: wrap its body in `provide { … } { … }`.

- A linear `Option<T>` bound to `.None` cannot be reassigned later: have one function return the whole tuple. Release it with `match move`.
- The launcher sleeps in `std.sys.Poll` on stdin and a `Waker` that workers ring after they send (not on Windows, which cannot poll a console).

- A trap writes its message before `std.os.term_exit_*` restores the terminal (`push_trap_body` in the compiler's
  `llvm_rt_prelude.blood`), so `crash_shim.c` holds the line until `_exit`, after the restore.
- The Rust HTTP client is ureq 2, not reqwest: it follows a 307 or 308 only for a request with no body, drops `Authorization` on every redirect, and fails on the fifth 3xx.

### Windows

- Build paths with `anyr.lu.join` and `anyr.lu.parent`, or the `_in(std.path.host_flavor(), …)` functions: plain `std.path.join`, `parent` and `file_name` use Unix rules on every system. Change a file's mode with `anyr.lu.set_mode`.
- PowerShell and cmd set `USERPROFILE`, not `HOME`: use `anyr.state.home_dir()`.
- npm installs agents as `.cmd` files, which Blood refuses to start (CVE-2024-24576). `anyr.proc.command` runs them through cmd.exe with every argument quoted: never build that line by hand.
- Blood starts only files that end in `.exe`, so a staged update does too. A running `.exe` cannot be replaced, only renamed (`autoupdate.swap_in_windows`).
- There is no `exec`: run the child, wait, and exit with its code.
- A trap writes with `WriteFile` there: `crash_shim.c` takes that over in place of `dprintf`.

## Rules

- Never run a Blood build of `anyr` against the real home: always set `ANYROUTER_HOME` to a temp
  directory, plus `ANYR_NO_UPDATE=1` and `ANYR_TELEMETRY=0`. The config file holds real keys.
- Never print a full `sk-ar-v1-…` key or `rk_…` token.
- `~/.anyrouter/config.yaml` is shared with two other CLIs. Port `../src/config.rs` line by line; do not
  round-trip the file through `pkg/yaml`, which would drop comments and unknown keys.
- Blood's TLS and cryptography are unaudited, so this build is opt-in and experimental. Say so
  wherever it is offered.
- `feat(blood):`, `fix(blood):`, `perf(blood):` commits. Stage exact paths.
