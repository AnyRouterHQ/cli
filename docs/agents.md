anyr for agents and scripts

Read this once, then call anyr without a TTY.

Discover
  anyr commands --json          Every command with its flags, subcommands,
                                aliases and whether it has JSON output
  anyr schema [command [sub]]   Typed map (anyr.schema/v2): flag types, args,
                                auth (none|sk|ak), mutating, idempotent, exit
                                codes, and output: a JSON Schema of the --json
                                stdout (output_passthrough: the API's body)
  anyr <command> --help         The full text for one command

Output
  --json                        One envelope on stdout for every command that
                                has a JSON form: {"ok":true,"data":…}. On any
                                command, an error becomes
                                {"ok":false,"error":{"code":"not_signed_in",
                                "exit":3,"message":"…","hint":"…",
                                "retryable":false,"request_id":"…"}}
                                on stdout too; people text goes to stderr.
                                retryable is true for exits 6 and 8, and for a gateway 502, 503 or 504; request_id
                                is there when the server's reply carried one.
                                Not wrapped: api (the server's body), schema,
                                commands, help and eval (their own documents)
  ANYR_OUTPUT=json              The same as passing --json to every command
  --quiet, ANYR_QUIET=1         No update notices and no background update
  --no-input, ANYR_NO_INPUT=1   Never prompt, never open the launcher or a
                                browser, even on a terminal
  NO_COLOR=1                    No ANSI colour (also off whenever stdout is not
                                a terminal)
  Without a TTY, anyr shows no prompts, spinners or update notices. Commands
  that would ask first need --yes; without it they exit 2 and the hint is
  the same command with --yes added (a --key value becomes
  "$ANYROUTER_API_KEY").

Exit codes
  0  ok            success
  1  failed        the request or command failed; error.code not_found
                   when the model, key, id or resource does not exist
  2  bad_usage     bad flag, argument or subcommand, or --no-input needed a
                   value; error.code confirm_required when it asks first
  3  not_signed_in no key, a rejected key, or a key without the scope
  4  credits_exhausted  HTTP 402; add credits or change plan
  5  byok_required HTTP 403; the model needs your own provider key
  6  rate_limited  HTTP 429; retry later
  7  agent_not_installed  the agent binary is not installed
  8  gateway_unreachable  no answer: DNS, TLS, connect or timeout; retry
                   reads freely, and writes only when they are idempotent
  130 interrupted  stopped by a signal

Auth
  ANYROUTER_API_KEY=sk-ar-v1-…  Inference key; no login needed
  ANYROUTER_MANAGEMENT_KEY=ak_… Needed for presets, byok, device removal,
                                keys rotate and stats summary|usage|keys
  anyr whoami --json            Check which account a key belongs to

Ask a model
  anyr chat "Reply with ok" --json
      {"id":"…","model":"…","content":"ok","finish_reason":"stop","usage":{…}}
  git diff | anyr chat "Review this diff" - --no-stream
  anyr generation <id> --json   Cost, provider and latency of that call
  anyr models --json            The catalog (filter: --free, --type, --search)
  anyr embed "text" --json      Embeddings
  anyr extract doc.txt --fields a,b   Structured JSON from a text file
  anyr decision --model <id> --state … --questions '{…}' --json

Shared prompts
  anyr prompt trending --json   Most used this week; also list --sort, --category
  anyr prompt search code review --json   Find prompts; no key needed
  anyr prompt get <slug>        The prompt text alone, ready to pipe
  anyr prompt vote <slug> up    One vote per account
  anyr prompt review <slug> --rating 4 "…"   Your one review; a rerun edits it

Safe to rerun
  anyr keys create --name ci --if-missing --json
                                The newest active key named ci if one exists
                                ({"created":false,…}, never its secret), else a
                                new one ({"created":true,"key":…})
  --if-exists on keys revoke, byok rm, presets rm, artifact rm, apps rm
                                A target that is already gone (404) exits 0
                                with {"deleted":false}; other errors keep
                                their exit codes

Account
  anyr credits --json           Credits (same as anyr usage --json)
  anyr credits history --json   Credit ledger (same as anyr transactions)
  anyr stats [report] --json    Analytics; the API's JSON unchanged. Reports:
                                summary usage keys (yours, need ak_), models
                                burn (platform-wide, no key)
  anyr logs --json              Recent requests
  anyr keys list --json         API keys
  anyr api <resource> [verb]    Any dashboard resource; anyr api METHOD /path
                                for raw calls (like gh api)

Call MCP tools (the AnyRouter gateway, plus your connected servers)
  anyr mcp tools                 The listed tools, one line each
  anyr mcp tools "search the web" --json
                                 Find others; each with input_schema and hints
  anyr mcp call <tool> ['{json}' | - | @file] --json
      anyr mcp call models_list '{"task":"coding","rank":true,"limit":1}'
  A tool that does not say it only reads or destroys nothing needs --yes
  (search results say neither, so every unlisted tool does). The tool's own
  error exits 1; an unknown tool is not_found (hub tools need an ak_ key).

Publish
  anyr artifact publish page.html --json      A page or folder to a URL
  anyr publish <app> doc.json                 A JSON document to an app

Agents and accounts, no TTY
  printf '%s\n' "$KEY" | anyr login --key-stdin
  anyr agents set claude --model <id> --profile <name>   (--key-stdin, --args=)
  anyr agents list --json       installed, path, model, profile, key_source
  anyr agents unset claude --model     anyr agents install claude --yes
  anyr auth status --local --json      Every saved account, no network
  A missing agent exits 7 and names the rerun (anyr claude --install)

Launch a coding agent with an AnyRouter key
  anyr claude --dry-run         Print the command and env, launch nothing
  anyr claude --yes --model anyrouter/auto
