# AGENTS.md

Native Rust CLI (`anyr`) for the AnyRouter gateway. One crate, lib plus bin. Stay on 0.1.x.

## Commands

| Task | Command |
| --- | --- |
| Test | `cargo test --locked --all-targets` |
| Clippy | `cargo clippy --locked --all-targets` |
| Format | `cargo fmt --check` |
| Size | `cargo bench --bench bench -- measure --bin target/release/anyr --asset anyr-linux-x86_64 --kind native --out /tmp/anyr-bench.json` (stripped linux x86_64 ≤ `LINUX_X86_64_BUDGET_BYTES` in `benches/bench.rs`, now 4,080,000 bytes; each timed command ≤ 5 ms median) |
| Live (prod, free models only) | `ANYROUTER_E2E_API_KEY=sk-ar-v1-… cargo test --test e2e_live -- --test-threads=1 --nocapture`. Real agents come from `ANYR_E2E_AGENTS` (`label=tool=path;…`). Runs in `ci.yml` `live-e2e` and every 6 h in `live-smoke.yml`, which opens a `cli-regression` issue on failure. |

Version lock is also enforced in `tests/release_lock.rs`.

## Invariants (do not break)

- Before starting a fix, look for an unmerged branch or worktree that already has it, and land a finished fix the same day.
- `cargo test` does not cover the browser build or the Blood port. Before pushing a change in `src/`, run `cargo check --locked --target wasm32-unknown-unknown --no-default-features`. When it changes a command, flag, help text or output, port it to `blood/` in the same push and run `python compare/diff.py --seed 1 --count 2000`.
- Keep `Cargo.toml`, `package.json`, and `.release-please-manifest.json` on 0.1.x. `release-please-config.json` uses `"versioning": "always-bump-patch"`, so `feat!` still bumps patch only.
- Releases: an agent merges the release-please PR when a batch of fixes is worth a new build, and at least once a day when there is something new. CI on `main` must be green for the released commit. Never use `--auto`. After the merge, wait for `release-binaries.yml`, then install the release in a clean HOME and try what changed.
- Do not rename fields in `~/.anyrouter/config.yaml`. The TypeScript CLI reads the same file (`relay_token`, `relay_device_id`, and the rest).
- Never print full API keys (`sk-ar-v1-…`) or relay tokens (`rk_…`). Mask with `mask_api_key`. Tests such as `upgrade_does_not_print_full_sk_ar_key` assert redaction.
- Keep wasm building with `--no-default-features`. New deps on the non-native path must compile there.

## Conventions

- Conventional commits. `.githooks/prepare-commit-msg` appends two Co-authored-by trailers. Opt out with `ANYR_SKIP_COAUTHORS=1`. Enable with `./scripts/install-hooks.sh`.
- `.githooks/pre-push` runs `cargo fmt --check` and clippy. Skip with `ANYR_SKIP_PREPUSH=1`.
- CI runs tests with `cargo nextest run` (profile in `.config/nextest.toml`). `cargo test` still works locally.
- Error strings are human sentences. Use `map_err` plus `format!` and name the failing subject.
- Unit tests live in `#[cfg(test)]` next to the module. Integration tests spawn `env!("CARGO_BIN_EXE_anyr")` with a fresh `ANYROUTER_HOME`.

## Gotchas

- The Apple system model reaches `anyr chat` and the picker only behind `LOCAL_MODEL_BUILD` in `src/cmd/models.rs` (a `const`, true on aarch64 macOS and in unit tests). Put new code for it behind that const, and check the stripped linux x86_64 size against main.
- `ratatui = "=0.29.0"` and `crossterm = "=0.28.1"` are exact-pinned on purpose.
- npm `@anyr/cli@latest` is still the old JS CLI. Native publishes use `--tag next` until a human retags.
- npm publishes by trusted publishing (OIDC) from `npm-publish.yml`: no token. It needs `id-token: write`, Node 24 and the Trusted Publisher entry on npmjs.com, which names that workflow file, so do not rename it.
- The npm copy of the README and homepage carries `utm_source=npm` links, set at publish time by `npm-publish.yml`. Keep web-page links as `](url)` or `<url>` so they are tagged.
- Beta prereleases come from the `ci.yml` matrix on every push to `main`.
