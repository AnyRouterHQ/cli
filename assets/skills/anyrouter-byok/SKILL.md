---
name: anyrouter-byok
description: Bring your own provider keys (BYOK) to AnyRouter so matching requests run on the user's own OpenAI, Anthropic, Google, Z-AI, or other account, or donate a key to the shared pool. Use when the user wants to add, test, remove, pin, or donate a provider key, asks why a request did or did not use their key, or mentions BYOK.
---

# Bring your own key

With BYOK, requests for a provider go out on the user's own key. The provider bills the user, and AnyRouter adds no markup. Logs, routing, and presets still work. Docs: https://anyrouter.dev/docs/features/byok.md. Per-provider steps: https://anyrouter.dev/docs/features/byok-providers.md.

## Handle the key safely

A provider key is a secret. Never put it in a command argument, a file, a commit, or a chat reply, and never ask the user to paste it into the conversation. Point them to one of these paths:

- Dashboard: https://anyrouter.dev/dashboard/byok. The key field is write-only, and AnyRouter checks the key with the provider before saving it.
- CLI, which reads the key from `$ANYR_BYOK_KEY`, from stdin, or from a hidden prompt, and never from an argument:

```bash
export ANYROUTER_MANAGEMENT_KEY=ak_…   # management key with read:byok and write:byok
anyr byok providers                   # providers that accept BYOK
anyr byok add <provider>              # private to this account
anyr byok test <provider>             # one real call with the saved key
anyr byok list
anyr byok rm <provider>               # asks first; --yes only when the user asked
```

`anyr byok` needs an `ak_` management key. An `sk-ar-v1-` inference key is refused.

## Routing

1. A request header `X-AnyRouter-BYOK-Key: <alias>` uses only the listed keys, unless `X-AnyRouter-BYOK-Fallback` also allows the pool or credits.
2. Keys marked **Always use** go first. **Prefer** falls back on errors. **Strict** does not, but it relaxes to Prefer after three `401` or `402` responses in a row.
3. Other BYOK keys go next, by the provider's load-balancing setting.
4. Otherwise managed capacity serves the request and bills credits.

The request log's `byok_key_alias` shows which path served a request. Use it to answer "did my key get used?". `account_get` with `include: ["byok"]` on the AnyRouter MCP server shows whether a saved key is enabled and working, not which requests used it.

## Donating to the pool

`anyr byok add <provider> --donate` shares a key with the community pool after the user accepts the pool terms. A donated key the pool can use can unlock the Go plan. Explain the terms first and link https://anyrouter.dev/docs/features/shared-pool.md. Never pass `--yes` for a donation the user has not explicitly agreed to.
