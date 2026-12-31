---
id: @now
kind: registry
summary: Who is doing what and what is waiting, on one board (not built yet)
spec_hash: 539f2d798ae22e87
---

# @now

Will show one board of the sessions at work and what each one waits for. It is not built yet, so it answers only that.

## What comes back

`get {"ids":["@now"]}` gives `status`, which is `not_supported`, and `note`, which says where to look meanwhile. There are no rows: an empty board would read as nothing waiting.

## Example

```
get {"ids": ["@now"]}
```

## See also

- [brief](../mcp-tool/brief.md): who holds what, until this is built
