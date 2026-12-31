---
id: @sessions
kind: registry
summary: The sessions FlynnOS has seen, and what each one is doing
spec_hash: 03a1ed3ecf5e7957
---

# @sessions

Lists the sessions: one per chat or helper that called [brief](../mcp-tool/brief.md). It answers who is working and with which model.

## What comes back

`get {"ids":["@sessions"]}` (also `@sessions/live`) lists the live sessions and counts the others as `not_live`; `@sessions/all` adds the idle ones.

Each row has `id`, `agent`, `door`, `status`, `idle_s`, `briefs` and `writes`, and, when there is one, `cursor`, `focus` and `model_claimed` (self-reported, never checked).

## Example

```
get {"ids": ["@sessions"]}
```

## See also

- [brief](../mcp-tool/brief.md): where a session handle comes from
- [get](../mcp-tool/get.md): how registries are read
