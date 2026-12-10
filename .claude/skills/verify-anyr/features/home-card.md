# Home card

Running `anyr` with no arguments in a terminal opens the launcher home: a header with the build, account and credits, the agent list with one row selected, shortcut rows and a footer of keys.

## Sub-features

- `home-header` shows version, channel, account (`profile · email · username`) and `credits $<balance>`.
- `home-agents` lists installed agents; `+ show not installed (N)` folds the rest; the selected row starts `❯`.
- `home-footer` shows `↵ launch   m model   c configure   a account   s settings   ? keys   q quit`.
- `home-lookup-error` shows `Could not load your account from <url>` and `r retry` when the gateway answers an error.
- `home-quit` `q` exits 0 and restores the terminal.

## How to get to it (user POV)

- Run `anyr` with no arguments in an interactive terminal.

## Driving it with tx.sh

Preconditions: baseline; stub `claude` on PATH; mock serves `/v1/me`, `/v1/key`, `/v1/credits`.

- **Open.** `TX <run> start` then `TX <run> wait '$133.83' 15`. Header shows `credits  $133.83` and `account  default · verify@example.com · verify`.
- **Capture.** `TX <run> shot home`. File contains `❯ claude` and the footer string.
- **Lookup error.** Stop the mock (`kill $(cat <run>/mock.pid)`), `TX <run> start`, `TX <run> wait 'Could not load your account' 15`; the header shows `credits  HTTP` or a network note and `r retry`. Restart the run, not the mock.
- **Quit.** `TX <run> keys q`; `evidence/exit-code.txt` reads `EXIT=0`.

## Gotchas

- The header fills in after the lookups; waiting on `anyr` returns before the balance is there. Wait on the balance.
- A mock without `/v1/*` routes (the repo's `scripts/smoke_mock.py` only serves `/api/v1`) renders `credits HTTP 404`. Use `scripts/mock_gateway.py`.
- Seen on a build with no agents installed: only `+ show not installed`. The stub `claude` is what makes the row appear.
- `home-lookup-error` and `home-quit` were read from the source and the first screen, not run in the proof run.
