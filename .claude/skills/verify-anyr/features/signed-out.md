# Signed-out home

With no saved key the home card shows `account  not signed in` and offers sign-in instead of launch.

## Sub-features

- `signedout-header` `account  not signed in` and `press l to sign in`.
- `signedout-footer` `↵ sign in and launch   l sign in …`.
- `signedout-login` `l` starts the browser login (not driven: it opens a browser).

## How to get to it (user POV)

- Run `anyr` with a config that has no `api_key`.

## Driving it with tx.sh

Preconditions: baseline, then remove the key line: `sed -i '/api_key:/d' <run>/home/.anyrouter/config.yaml`.

- **Open.** `TX <run> start`; `TX <run> wait 'not signed in' 10`; `TX <run> shot signed-out`.
- **Assert.** The shot contains `press l to sign in` and the footer `↵ sign in and launch`; `mock.log` shows no `/v1/me`.
- **Quit.** `TX <run> keys q`.

## Gotchas

- Observed once by hand during the proof, not scripted. Do not press `l` or Enter: login opens a browser on the real host.
- A `$ANYROUTER_API_KEY` in the caller's env counts as signed in. `env.sh` unsets it.
