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

## Checks

```sh
export PATH="$HOME/.blood/bin:$PATH"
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
