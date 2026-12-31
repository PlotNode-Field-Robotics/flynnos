---
id: @sessions
kind: registry
summary: The agent sessions that are working with FlynnOS now, and counts about them
spec_hash: 03a1ed3ecf5e7957
---

# @sessions

Who is working with FlynnOS at the moment. Each time an agent calls `brief` without a session it gets one, and this list shows them.

## What comes back

`sessions`, one row each: `id`, `agent`, `door`, `status`, `idle_s` (seconds since its last call), `cursor`, `focus`, `briefs` and `writes`. A value a session does not have is left out. `counters` counts sessions made, writes sent with no session, and changes the safety gate warned about or refused.

Only live sessions are listed. `not_live` counts the others and `@sessions/all` lists them too. Where sessions are not set up, `enabled` is false.

## Example

```
get {"ids":["@sessions"]}
get {"ids":["@sessions/all"]}
```

## See also

- [brief](../mcp-tool/brief.md): where a session comes from
- [@card](../registry/card.md): the signed summary for your own session
