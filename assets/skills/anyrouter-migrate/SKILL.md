---
name: anyrouter-migrate
description: Move a project's LLM calls from OpenAI, Anthropic, or OpenRouter to AnyRouter by changing the base URL, key, and model ids, then prove it with one real request. Use when the user asks to add AnyRouter to a codebase, switch providers to AnyRouter, or point an app or agent at AnyRouter.
---

# Migrate a project to AnyRouter

Read the guide for the source provider (listed at the end) before editing. Edit as little as possible: reuse the existing client and change only where it points.

1. **Inventory.** Find every OpenAI, Anthropic, and OpenRouter client, base URL, key env var, and model id. Show the user the planned changes before editing.
2. **Decide the defaults.** Ask which env var holds the key and how the model is chosen. If the user says to decide, use `ANYROUTER_API_KEY` and `ANYROUTER_MODEL`.
3. **Point the client at AnyRouter.**
   - OpenAI SDK or any OpenAI-compatible client: base URL `https://anyrouter.dev/api/v1`.
   - Anthropic SDK: base URL `https://anyrouter.dev/api`. The key goes in `x-api-key` or `Authorization: Bearer`. Keep the Anthropic SDK only if the code uses Messages-only features.
   - OpenRouter: change the base URL. `HTTP-Referer` and `X-Title` keep working, and `X-AnyRouter-Title` takes precedence over `X-Title`.
4. **Map model ids** to `provider/model` with the AnyRouter MCP server's `models_list` tool or `anyr models --search <name> --json`. If an id has no match, keep it and leave a TODO that names it. Never guess.
5. **Keep behavior.** Request shapes, streaming, tool calls, retries, and error handling stay as they were.
6. **Update docs and config.** Rename key variables in `.env.example`, the README, and CI secrets. Never write a real key.
7. **Prove it.** Send one short request through the changed code path, streaming too if the app streams. A `401` means the key is wrong, `402` means the account needs credit, and `403 free_tier_requires_subscription` means a Free-plan account called a free model (`anyrouter/free` or `:free`) it cannot use yet: https://anyrouter.dev/docs/guides/errors.md. Fix any other failure before you call the work done.
8. **Report** the files changed, ids left as TODO, what you ran to prove it, and anything you skipped.

Guides to cite:

- https://anyrouter.dev/docs/guides/migrate-from-openai.md
- https://anyrouter.dev/docs/guides/migrate-from-anthropic.md
- https://anyrouter.dev/docs/guides/migrate-from-openrouter.md
