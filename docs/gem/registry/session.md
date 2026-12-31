---
id: @session
kind: registry
summary: One session's own sheet (not built yet)
spec_hash: d1c17dd1bbcb8dec
---

# @session

Will show one session's sheet: what it wrote, what it holds and what it left open. It is not built yet, so it answers only that.

## What comes back

`get {"ids":["@session/s-1-ab12"]}`, with a session handle after the `/`, gives `status`, which is `not_supported`, and `note`, which says where to look meanwhile.

## Example

```
get {"ids": ["@session/s-1-ab12"]}
```

## See also

- [brief](../mcp-tool/brief.md): where a session handle comes from
