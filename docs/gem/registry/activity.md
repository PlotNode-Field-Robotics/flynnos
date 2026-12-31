---
id: @activity
kind: registry
summary: The newest calls made to FlynnOS, as shapes only, for a live view
spec_hash: ee3e4613e0f34b13
---

# @activity

A live view of what is being done in FlynnOS right now: which tools were called, on which ids, and how long they took. It holds only the shape of each call, never the text you or a tool wrote.

## What comes back

`events`, oldest first, with `cursor`, the number of the last one, and `epoch`, which changes when the feed starts over. `window` is the most events one read gives, and `truncated` is true when some were left out to fit.

A connection over the network sees only its own agent's calls. A local one sees every agent's calls except its own. A call that only reads this list is not recorded.

## Example

```
get {"ids":["@activity"]}
```

## See also

- [@sessions](../registry/sessions.md): who is connected
- [history](../mcp-tool/history.md): what changed in the records
