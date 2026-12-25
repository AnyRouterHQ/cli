---
name: anyr-cli
description: Use the anyr command line (alias anyrouter) to sign in, launch Claude Code, Codex, OpenCode, or other coding agents through AnyRouter, pick models, check credits and logs, and manage keys from a terminal or script. Use when the user mentions anyr, wants to run a coding agent on AnyRouter models, or needs AnyRouter account data in a shell.
---

# anyr CLI

`anyr` is a native binary that points coding agents at AnyRouter. A launch passes the gateway URL and key to the agent through its environment and does not edit the agent's config files (`fx` is the exception: `anyr fx` adds one `providers.anyrouter` entry, without a key, to `~/.fx/settings.json`). Docs: https://anyrouter.dev/docs/cli.md. Source and releases: https://github.com/AnyRouterHQ/cli.

## Install and sign in

```bash
curl -fsSL https://anyr.dev/cli.sh | bash   # installs to ~/.local/bin, verifies checksums
anyr login                                  # browser; use --device on a server
anyr whoami                                 # confirm the account
```

Scripts and CI skip login: set `ANYROUTER_API_KEY` to an `sk-ar-v1-` key.

## Launch an agent

```bash
anyr claude                          # Claude Code (alias: anyr cc)
anyr claude --model anyrouter/free   # pick a model
anyr claude --dry-run                # print what the launch would set
anyr codex                           # also: opencode, pi, grok, pool, and more (anyr help --all)
```

To run Claude Code on AnyRouter without the CLI, set `ANTHROPIC_BASE_URL=https://anyrouter.dev/api` and `ANTHROPIC_AUTH_TOKEN` to the key. Guide: https://anyrouter.dev/docs/guides/claude-code.md.

## Everyday commands

```bash
anyr models --free                # also --search <text>, --type chat|embedding|decision
anyr models show <id>             # price per 1M tokens, context, providers
anyr chat "Reply with ok" --json  # one request; pipe input with: git diff | anyr chat "Review this" -
anyr usage                        # credits remaining
anyr logs                         # recent requests
anyr keys list
anyr keys create --name ci --if-missing --json   # safe to rerun
```

## From scripts and agents

Run `anyr help agents` once. It covers the contract:

- `--json` prints one envelope on stdout: `{"ok":true,"data":…}`, or on failure `{"ok":false,"error":{…}}` with `code`, `exit`, `message`, `hint`, and `retryable`. `api`, `schema`, `commands`, `help`, and `eval` print their own documents, but their errors use the same envelope.
- Exit codes: 0 ok, 1 failed (including `not_found`), 2 usage or needs `--yes`, 3 not signed in, 4 out of credits, 5 needs your own key, 6 rate limited, 7 agent not installed, 8 gateway unreachable.
- `anyr schema <command>` prints typed flags and the JSON Schema of the output.
- Without a TTY nothing prompts. A command that would ask exits 2 (`confirm_required`) until you add `--yes`. Only add `--yes` when the user asked for that action.

Some account commands, such as `byok`, `presets`, `keys rotate`, and `stats summary|usage|keys`, need a management key in `ANYROUTER_MANAGEMENT_KEY` (`ak_…`). When a command needs one, its error names the scopes. Create it at https://anyrouter.dev/dashboard/management-keys.
