---
name: anyrouter-decisions
description: Call AnyRouter's Decisions API, which scores application state against typed questions (yes/no, choice, score) and returns probabilities instead of chat text. Use when the user wants to classify, triage, route, gate, or score inputs with structured answers, mentions the Decisions API, systemone, anyrouter/decision, or typesafe/jev, or runs anyr decision.
---

# Decisions API

`POST https://anyrouter.dev/api/v1/decisions` takes `state` plus a map of typed `questions` and returns structured `answers`. It is not chat. Never send a decision model to `/chat/completions`; it is rejected there. `/api/v1/systemone` is the same handler; prefer `/decisions`. Reference: https://anyrouter.dev/docs/api-reference/systemone.md.

Auth is an inference key: `Authorization: Bearer $ANYROUTER_API_KEY`.

## Model

- `anyrouter/decision` routes to a healthy free decision model with fallback. AnyRouter pays the upstream, so it costs no credits. It is open to paid plans, Free accounts verified by a top-up, and Pool donors; others get `403 verified_account_required`. On some plans it counts toward the daily free requests: https://anyrouter.dev/docs/features/pricing.md.
- A catalog id from `anyr models --type decision` pins one model; `typesafe/jev` is an alias for a current Jev release. A pinned model runs on a free platform route when one exists, otherwise on the user's own provider key, added at https://anyrouter.dev/dashboard/byok.
- This endpoint has its own per-minute cap, set by plan: https://anyrouter.dev/docs/features/rate-limits.md. A `429` carries `Retry-After`. Back off; do not loop.

## Request

| Field | Type | Notes |
| --- | --- | --- |
| `model` | string | `anyrouter/decision` or a decision model id |
| `state` | string, object, or array | What to evaluate |
| `questions` | object | Non-empty map of id to `{ type, instructions, criteria? }`. Never an array. |

| `type` | `criteria` | Answer fields |
| --- | --- | --- |
| `noul` (yes/no) | optional `{ "true": "...", "false": "..." }` | `noul`, a probability from 0 to 1 |
| `choice` | required map of option to description or `null` | `choice`, `probabilities`, `confidence` |
| `score` | required ordered array of 2 to 10 levels | `score`, `legend`, `probabilities`, `confidence` |

```bash
curl -sS https://anyrouter.dev/api/v1/decisions \
  -H "Authorization: Bearer $ANYROUTER_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "anyrouter/decision",
    "state": "Help! My payouts have been failing for 3 days.",
    "questions": {
      "is_urgent": { "type": "noul", "instructions": "Does this convey urgency?" }
    }
  }'
```

The response names the model that answered and carries `answers` keyed by question id, plus `usage`.

From a terminal:

```bash
anyr decision --model anyrouter/decision \
  --state 'Help! My payouts have been failing for 3 days.' \
  --questions '{"is_urgent":{"type":"noul","instructions":"Is this urgent?"}}' --json
```

## Designing questions

- Use one question per independent fact. Give each a stable id the code branches on.
- Prefer `noul` for gates and `choice` for routing. Use `score` only when the levels are truly ordered.
- Act on probabilities with explicit thresholds in code, and log the raw answer so you can tune them later.
