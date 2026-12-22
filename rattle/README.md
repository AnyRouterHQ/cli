# Rattle (experimental)

A second, experimental implementation of parts of the CLI in
[Rattle](https://github.com/anthropics/Rattle), Anthropic's research-preview,
Rust-like verified language. This folder is additive: `cargo` ignores it, and
the shipping CLI is still the Rust crate in `src/`.

Status: **compiled and tested, not proved**. The three ports build to object
code with a locally bootstrapped Rattle compiler. The bootstrap ran on this
15 GB host with one job in about 8 hours, below its recommended 32 GiB. The
civil benchmark prints the same checksum as Rust, and all nine `#[test]`
functions pass through Rattle's test harness. No proofs were checked. See
`report.html` for the full study and measurements.

## Layout

| Path | Contents |
| --- | --- |
| `civil/src/lib.rt` | Rust-dialect port of `../src/civil.rs` (UTC calendar math) |
| `civil/BUILD.bazel` | `rattle_library` rule for the port |
| `sort/src/lib.rt` | Port of `../src/sort.rs` (shared stable sort, map, set) |
| `redact/src/lib.rt` | Port of `../src/key.rs` secret masking |
| `bench/` | The same benchmark in Rattle and Rust |
| `bench.sh` | Builds both sides, runs each N times, appends to the history |
| `bench-history.md` | Every benchmark run, so builds can be compared over time |
| `bench-history-ci.md` | The GitHub Actions runs, kept apart because the runner's specs differ |
| `toolchain-ci.yml` | GitHub Actions workflow that bootstraps the toolchain |
| `report.html` | Research report: what Rattle can and cannot do for this CLI |

## Verifying on a capable machine

x86-64 Linux with AVX2, Bazelisk installed as `bazel`, and at least 32 GiB of
memory:

```sh
# once, in a Rattle checkout
./rattle/bootstrap.sh          # 4-6 hours
# then, from this folder, with build/rattle on PATH
bazel test //civil:civil
```

## Without a 32 GiB machine

Rattle publishes no prebuilt compiler, so the toolchain has to be built.
`toolchain-ci.yml` is a GitHub Actions workflow that runs `bootstrap.sh` on a
runner and uploads `build/rattle` as an artifact. Put it in a fork of
`anthropics/Rattle` at `.github/workflows/build-toolchain.yml` and run it from
the Actions tab. Use a runner with 32 GiB or more; the default 16 GB runner may
hit the six-hour job limit.

The bootstrap sizes its own parallelism from free memory (up to 4 GiB per
job), so it can also run on a smaller machine, only slower.

## What can be ported today

Only modules that use nothing but `std` and no other CLI module. `civil.rs`
(79 lines), `sort.rs` (118) and the masking functions of `key.rs` are ported.
`parse.rs` and `completion.rs` also use only `std`, but they call the command
layer (`dispatch`, `key`, `portable`, `api`, `publish`, `artifact`, `help`,
`registry`), so that has to be ported first. Network, TLS, WebSocket, TUI and
process spawning are blocked by Rattle's missing library support.
