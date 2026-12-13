---
id: @kinds
kind: registry
summary: Every kind of record the store knows, with its type, prefix and fields
spec_hash: fba4631d9f493b89
---

# @kinds

`get @kinds` lists every kind the store knows, one row each, with the record `type` it belongs to (one of the fourteen record types: ticket, project, article, asset, place, reading, decision, rule, checkpoint, open_loop, person, service, device, mark).

## What comes back

The ticket rows come first: `kind`, `type` (always `ticket`), `statuses` (each with its group) and the fields beyond the shared ones. The rows of the newer record kinds follow: `kind`, `prefix`, `type`, `class` (1 agents write freely, 2 stays proposed until the owner confirms), `append_only`, `fields` (a trailing `*` marks a required one) and, on `status_update`, `use` (when to write one). Only Flynn writes a `mark`; the `mark` row is there so an agent can read them. Beside the rows come `prefix`, `groups`, `base_fields`, `resolutions`, `priorities`, `computed` and `lanes`, which describe tickets.

## Example

```
get {"ids":["@kinds"]}
```

Why: an agent can learn every kind and its fields in one read instead of guessing.

## See also

- [get](../mcp-tool/get.md): the tool that reads a registry
- [mark](../item-kind/mark.md): the record kind Flynn's highlights and notes use
