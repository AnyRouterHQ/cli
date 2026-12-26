# anyr in Blood (experimental)

The AnyRouter CLI, written again in [Blood](https://blood-lang.org), next to the Rust original. Both
builds have to pass the same integration tests, and CI compares them on every push: size, build
time, startup, memory, request latency and how many tests pass. See `../compare`.

> **Do not use this build for real work.** Blood is early pre-alpha, and its TLS and cryptography are
> unaudited, while this program sends your API key. The shipping CLI is the Rust one.

```sh
curl -fsSLO https://github.com/anomalyco/blood/raw/HEAD/tools/install/install.sh && sh install.sh --version 0.0.23
export PATH="$HOME/.blood/bin:$PATH"
cd blood && blood build --opt z -o ../target/blood/anyr
```
