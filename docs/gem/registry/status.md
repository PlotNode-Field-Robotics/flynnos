---
id: @status
kind: registry
summary: A status drawn from the ledger (not built yet)
spec_hash: f03e2de57c4cb3b3
---

# @status

Will draw a status of what was done from the ledger itself. It is not built yet, so it answers only that.

## What comes back

`get {"ids":["@status"]}`, or `@status/SU-1` to name a written update, gives `status`, which is `not_supported`, and `note`, which gives the call that lists the written updates.

## Example

```
get {"ids": ["@status"]}
get {"ids": ["@status/SU-1"]}
```

## See also

- [status_update](../item-kind/status_update.md): the written notes
