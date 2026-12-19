# Rattle (experimental)

A second, experimental implementation of parts of the CLI in
[Rattle](https://github.com/anthropics/Rattle), Anthropic's research-preview,
Rust-like verified language. This folder is additive: `cargo` ignores it, and
the shipping CLI is still the Rust crate in `src/`.

Status: **not compiled**. Bootstrapping the Rattle compiler needs 32 GiB of
memory and four to six hours on 12 cores; the host that wrote this port has
15 GB. See `report.html` for the full feasibility study and measurements.

## Layout

| Path | Contents |
| --- | --- |
| `civil/src/lib.rt` | Rust-dialect port of `../src/civil.rs` (UTC calendar math) |
| `civil/BUILD.bazel` | `rattle_library` rule for the port |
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

## What can be ported today

Only modules that use nothing but `std`: `civil.rs` (79 lines), `sort.rs`
(118), `completion.rs` (356), `parse.rs` (410). Network, TLS, WebSocket, TUI
and process spawning are blocked by Rattle's missing library support.
