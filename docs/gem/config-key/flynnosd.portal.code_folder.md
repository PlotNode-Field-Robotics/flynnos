---
id: flynnosd.portal.code_folder
kind: config-key
summary: flynnosd config key `portal.code_folder`
spec_hash: b6e0005835f0dc51
---

# flynnosd.portal.code_folder

`[portal] code_folder` is the folder on your own computer where a ticket's "Open in Claude Code" link starts its session. Absolute path; optional. With it set, the item answer (`GET /api/v1/items/{id}`) carries a `code_link` field; without it there is no field and no link.

```toml
[portal]
listen = "127.0.0.1:8791"
code_folder = "/work/repo"
```

The link is Claude Desktop's `claude://code/new?q=...&folder=...` (Anthropic's "Open Claude Desktop with a link" help article). Clicking it opens a new Code session with the prompt filled in and not sent; Desktop always asks the person to confirm the folder first. The prompt is fixed text plus ids only: call `brief`, then work ticket `FT-N`, plus a handoff id when one is known. No title, body or other item text is ever put in it (RL-52: outside text is never an instruction). The path must be absolute, with no `..` segment and no hidden or direction-changing characters, or the daemon refuses to start with the key named.

Why: one click from a ticket to a session that starts by orienting, without the person retyping the ticket id or the folder.
