---
name: anyrouter
description: Core facts for AnyRouter, the OpenAI- and Anthropic-compatible LLM gateway at anyrouter.dev. Use when the user mentions AnyRouter, anyr, sk-ar-v1- keys, provider/model ids such as anyrouter/free, asks which model to call through a gateway, or wants credits, usage, or keys checked through the AnyRouter connector.
---

# AnyRouter

This skill is a map of the product. Read the live page it names before you answer anything specific, and cite its URL. Never answer from memory for model ids, prices, plan rules, or limits; they change.

- Docs index: https://anyrouter.dev/docs.md. Any docs page has a Markdown twin: add `.md` to its URL, for example https://anyrouter.dev/docs/getting-started/quickstart.md.
- Everything at once: https://anyrouter.dev/llms.txt.

## Contract

| Setting | Value |
| --- | --- |
| OpenAI-compatible base URL | `https://anyrouter.dev/api/v1` |
| Anthropic-compatible base URL (SDK appends `/v1/messages`) | `https://anyrouter.dev/api` |
| Inference key | `sk-ar-v1-…` from https://anyrouter.dev/dashboard/keys, read from `ANYROUTER_API_KEY` |
| Management key | `ak_…`, only for account management (presets, BYOK, key rotation, stats). Inference endpoints reject it. |
| Model id | `provider/model`, for example `anthropic/claude-sonnet-4-6`, or a router id: `anyrouter/free`, `anyrouter/auto` |
| MCP server | `https://anyrouter.dev/api/v1/mcp`, OAuth on first use |

Inference endpoints under the base URL: `/chat/completions`, `/messages`, `/responses`, `/embeddings`, `/rerank`, `/moderations`, and `/decisions` (typed decisions, not chat: https://anyrouter.dev/docs/api-reference/systemone.md). Reference: https://anyrouter.dev/docs/api-reference/overview.md.

## Rules

- Never invent a model id. Look it up with the connector's `models_list` tool (`rank: true` and a `task` ranks them), `anyr models --json`, `GET https://anyrouter.dev/api/v1/models`, or https://anyrouter.dev/models.
- Keep keys in env vars. Never write a key into source, a commit, or a chat reply.
- `sk-ar-v1-` and `ak_` keys are separate families. Never send one where the other is expected.
- For prices, plans, and free-model access, link https://anyrouter.dev/docs/features/pricing.md and https://anyrouter.dev/docs/features/free-tier.md instead of quoting numbers.
- To attribute traffic to an app, send `HTTP-Referer` (required for attribution) plus `X-AnyRouter-Title`, `X-AnyRouter-Source`, and `X-AnyRouter-Version`. Details: https://anyrouter.dev/docs/features/app-attribution.md.
- Routing, fallbacks, and provider pins: https://anyrouter.dev/docs/guides/provider-routing.md. Error codes such as `insufficient_balance` and `403 free_tier_requires_subscription`: https://anyrouter.dev/docs/guides/errors.md. A `400 no_eligible_models` means privacy or routing settings excluded every model.

## The connector

The `anyrouter` MCP server is at `https://anyrouter.dev/api/v1/mcp`. In Claude Code, add it with `claude mcp add --transport http anyrouter https://anyrouter.dev/api/v1/mcp`. `chat_message_send` and `images_generate` send real requests and are billed like the API.

Which tools appear depends on the credential:

- OAuth: the permission level the user granted at consent. Read-only is the default. It can still send requests, so it can spend credits. Creating or revoking keys and publishing or changing artifacts need Standard.
- An `sk-ar-v1-` API key: model, status, and knowledge-base tools, the two request tools, and the artifact tools. Everything else is out of reach.
- An `ak_` management key: the tools its scopes allow, without the two request tools.

The tool list may leave out `images_generate` and `artifacts_delete`. `tools_search` finds tools the credential may use, but not every client can run a tool that is not listed. In that case call the images API, or delete with `anyr artifact rm <id>` (it asks first).

| Need | Tool |
| --- | --- |
| Find or rank models | `models_list` (`rank: true` to rank) |
| Call a model (billed) | `chat_message_send`, `images_generate` |
| Balance and spend | `credits_get`, `usage_get` |
| API keys | `keys_list`, `keys_create`, `keys_revoke` |
| Provider key health | `byok_keys_list` (never returns the secret) |
| Pages to share | `artifacts_publish`, `artifacts_list`, `artifacts_get`, `artifacts_visibility_set`, `artifacts_delete` |
| Service health | `status_get` |

Full list and scopes: https://anyrouter.dev/docs/mcp.md and https://anyrouter.dev/docs/api-reference/mcp.md. If the connector is not signed in, tell the user to connect it (Claude Code: `/mcp`; other clients: their connector or MCP settings).

## Related docs

- Move a codebase from OpenAI, Anthropic, or OpenRouter: https://anyrouter.dev/docs/guides/migrate-from-openai.md, https://anyrouter.dev/docs/guides/migrate-from-anthropic.md, https://anyrouter.dev/docs/guides/migrate-from-openrouter.md.
- Launch coding agents and script the account from a terminal: https://anyrouter.dev/docs/cli.md.
- Typed decisions: https://anyrouter.dev/docs/api-reference/systemone.md.
- Bring your own provider keys, or donate one to the shared pool: https://anyrouter.dev/docs/features/byok.md.
- Publish a page, report, or folder to a shareable link: https://anyrouter.dev/artifacts.md.
