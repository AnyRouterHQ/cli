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
- A command failure is `fails { anyr.exit.Fail }` (`Fail { code, message }`), printed once by the
  dispatcher. No tagged strings.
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

## Rules

- Never run a Blood build of `anyr` against the real home: always set `ANYROUTER_HOME` to a temp
  directory, plus `ANYR_NO_UPDATE=1` and `ANYR_TELEMETRY=0`. The config file holds real keys.
- Never print a full `sk-ar-v1-…` key or `rk_…` token.
- `~/.anyrouter/config.yaml` is shared with two other CLIs. Port `../src/config.rs` line by line; do not
  round-trip the file through `pkg/yaml`, which would drop comments and unknown keys.
- Blood's TLS and cryptography are unaudited, so this build is opt-in and experimental. Say so
  wherever it is offered.
- `feat(blood):`, `fix(blood):`, `perf(blood):` commits. Stage exact paths.
