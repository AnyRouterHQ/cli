---
name: anyrouter-artifacts
description: Publish an HTML page, Markdown note, React component, spreadsheet, diagram, or small folder to a stable AnyRouter link at anyrouter.dev/a/<id>, and update, list, or change who can see it. Use when the user wants to share a report, dashboard, or demo as a link through AnyRouter, mentions AnyRouter artifacts, or runs anyr artifact.
---

# AnyRouter Artifacts

An artifact is a hosted page at `https://anyrouter.dev/a/<id>`. Publishing again with the same id makes a new version at the same link. Read the agent guide before the first publish: https://anyrouter.dev/artifacts.md. API reference: https://anyrouter.dev/docs/api-reference/artifacts.md.

## Pick a path

| Where you are | Use |
| --- | --- |
| An agent with the AnyRouter MCP server (`https://anyrouter.dev/api/v1/mcp`) connected | `artifacts_publish` (text files, up to 1 MB) to create, or to edit with `id` and `base_version`. `artifacts_get` lists and reads. `artifacts_update` changes who can see it. `resources_delete` with `kind: "artifact"` deletes; confirm with the user first. `info_get` with `topic: "artifact_guide"` explains each kind of page. An OAuth Read-only sign-in can only list and read; publishing and changes need Standard |
| A terminal | `anyr artifact publish <file-or-dir>` |
| Code, a large file, or a folder | the REST API in the agent guide |

```bash
anyr artifact publish report.html --title "Weekly report"     # prints the URL
anyr artifact publish ./site --id <id> --label "v2"           # new version, same link
anyr artifact ls
anyr artifact visibility <id> unlisted
```

## Rules

- Artifacts are `private` by default. Only the owner can open a private link. Use `unlisted` to share a link, and `public` only when the user asks for it, because public pages are listed in the gallery and indexed.
- The entry file's extension decides how it renders: `.html` page, `.md` Markdown, `.jsx` or `.tsx` React, `.sheet.json` spreadsheet, `.mmd` Mermaid, `.svg` image, and source files as highlighted code. A folder opens `index.html` first. Set `entry_path` when it is ambiguous.
- React entries may import only the libraries the guide lists. Any other import is rejected with `422 unsupported_import`.
- Never publish secrets, keys, or personal data, and treat `unlisted` as readable by anyone who gets the link.
- After publishing, give the user the URL and the visibility you set.
