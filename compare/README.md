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

The report also gives the shortest argv that still disagrees.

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

Paths of the throwaway home, the gateway port, the proxy port, timestamps,
and the build version (including `(built …)`) are normalised. So are three
values that cannot match: `total_ms` and `latency_ms` (how long that
process waited), the milliseconds column of an eval row, a launch
directory `/run/<pid>/`, and the random name `relay pair` picks when none is
saved (`Picked the device name` and `relay_device_name`). Request order is
not compared. `status` and a launch start some calls together, so the
gateway can see either one first. A different method, path, header or body
still counts.
