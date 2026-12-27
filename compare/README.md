# compare

## Finding differences

`compare/diff.py` runs the same generated commands on the Rust and Blood
builds and prints where they disagree.

```
python3 compare/diff.py --seed 1 --count 2000
```

`--rust` and `--blood` default to the `bin` paths in `compare/langs.json`.
`--seed` rebuilds the same commands, `--count` is how many (default 2000),
`--jobs` is how many run at once (default 4). A difference exits 1. Repeat
one with the printed line, for example:

```
python3 compare/diff.py --seed 1 --count 2000 --only 218
```

The report prints each difference a CI log can judge on its own: the command,
both exit codes, then a diff of stdout, stderr, requests and files (40 lines
each, 15 differences). After that, a count per command. Exit 1 if anything
differed. `--no-fail` prints the same report and exits 0. The first 15 also
give the shortest argv that still disagrees, unless `--no-shorten`.

Every command stays on this machine. A fake gateway on 127.0.0.1 answers
every path from fixed replies. The command gets that gateway as `--base-url`
or in a throwaway config (and `ANYROUTER_BASE_URL` too). `HTTP_PROXY` and
`HTTPS_PROXY` point at a closed local port, `NO_PROXY` is `127.0.0.1`, and
`PATH` holds only fake agents, so a real `claude`, `codex`, `brew`, `npm`,
`open` or browser cannot start. The real home is not read. `upgrade`,
`update`, `uninstall`, `service` and `relay start` are left out: they would
change the machine or keep running.

The gateway picks a reply from the seed, the same one for both builds. Half
the cases are a normal reply. The rest are an error status (including 429
with and without `Retry-After`), an OpenAI or Anthropic or HTML or empty
body, a 200 that is empty or the wrong shape, a stream that is cut or odd,
a chunk that stops halfway, a 307 back onto the same gateway, or gzip when
the client asks for it.

Nine out of ten commands are valid: the right verb, subcommand and flags.
Chat, task, a real launch (the fake agent records its argv, stdin and the
files it was shown), and an interactive command with its answer on stdin
each come up often. The last tenth is missing, repeated or misspelt.
`--sequences N` runs N chains of 3 to 6 commands in one home, then runs the
last command again on the other build's home. The summary at the end counts
Rust's exit codes, how many
commands sent a request or wrote a file, the `METHOD path` pairs, and any
verb that never got past a usage error. Fewer than half doing real work is
a failure.

What is normalised, and why it is not a behaviour difference:

- The throwaway home, its parent (Windows and macOS point TEMP there), and the
  same path with `/` or `\`, either drive-letter case, a `\\?\` prefix, or a
  trailing `.exe` on the binary. Two builds spell one temp file differently.
- The gateway port and the closed proxy port.
- The build's own version and `(built …)` time.
- Timestamps, unix-second cache fields, and uuids.
- `/run/<pid>/` (a launch directory named by the process id).
- `total_ms`, `latency_ms`, and the milliseconds column of an eval row.
- The random device name `relay pair` picks when none is saved.
- `sk-ar-v1-…` and `ak_…` in the Authorization header (the run id).

Request order is not compared. `status` and a launch start some calls
together, so the gateway can see either one first. A different method, path,
header or body still counts. File modes are compared on Unix only (Windows
has no matching bits). Line endings are not stripped. `extract` is given a
real file. `sandbox` is only `up --dry-run`, which does not use the network.

## Relay traffic

`compare/relay.py` sends the same generated relay traffic through both
builds. One case is a fake cloud, a fake local model server, and one
`anyr relay start`, all on 127.0.0.1.

```
python3 compare/relay.py --seed 1 --count 100 --jobs 2
```

`--jobs` is 1 or 2. The other flags match this tool: `--seed`, `--count`,
`--only`, `--no-fail`, `--no-shorten`, `--self-check`. It reuses the gateway
and the normaliser. How a body is cut into frames is not compared, only the
bytes.
