# Proof: update-progress

Feature: `update-progress`
Entry points driven: `anyr update --channel beta` (fixture, non-TTY), `anyr update --check --channel beta`, `anyr update --channel beta` on a PTY
Harness: `.agents/skills/verify-anyr/control-anyr` (`launch`, `doctor`, `cli`, `pty`, `cleanup`)
Binary: `target/debug/anyr` from this checkout (`0.1.45`)
Isolated home: `/tmp/anyr-verify-20261202-060525-1516917/home` (removed by cleanup). Its seed profiles use `base_url: http://127.0.0.1:9/api`, so no run reached a real gateway.

Releases: `tests/fixtures/releases.json` via `ANYR_RELEASES_JSON` (offline). The channel comes from `--channel beta`: the config's `channel: stable` outranks `ANYR_CHANNEL` on a bare `update`.

## Results

| Artifact | Exit | Observable |
| --- | --- | --- |
| `update.txt` | 0 | `Updating v0.1.45 -> v0.2.0-beta.1 (beta channel)`, `✔ Would update to v0.2.0-beta.1`, the restart hint. Fixture mode does not replace the binary. |
| `check.txt` | 0 | `current:` / `latest:` / `channel: beta` and `update available`. |
| `tty.txt` | 0 | PTY transcript: 10 carriage returns, 6 distinct spinner glyphs, from-to, `beta channel`, the hint. |
| `frames.txt` | — | Counts for `tty.txt`. |

No agent was launched without `--dry-run`. No paid tokens. Regenerated for the new launcher; `control-anyr cleanup` leaves this tree in place.
