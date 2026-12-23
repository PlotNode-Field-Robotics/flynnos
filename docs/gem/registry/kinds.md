---
id: @kinds
kind: registry
summary: Every kind of record the store knows, with its fields and statuses
spec_hash: fba4631d9f493b89
---

# @kinds

The list of every kind of record, with the fields each takes and, for tickets, the statuses. Read it once instead of guessing field names.

## What comes back

`get {"ids":["@kinds"]}` gives one object with these keys beside `kinds`:

- `prefix` (`FT`), `groups`, `base_fields` (a trailing `*` marks the required one), `resolutions`, `priorities`, `computed` and `lanes`. They describe tickets.
- `field_types`: the type of each field by name, with its limits, and for a closed list its values (`low|normal|high|critical`). A row's own `field_types` lists only the fields whose type differs for that kind (and its status values, when the row has no `statuses`).

`kinds` holds the rows. The ticket rows come first: `kind`, `type` (always `ticket`), `statuses` (pairs of status and group) and `fields`, the fields beyond the shared ones. The `idea` row also has a `note` on how to capture one. The rows of the other record kinds follow:

- `kind`, `prefix`, `type` (the record type it belongs to) and `fields` (a trailing `*` marks a required one);
- `class`: 1 means agents write freely, 2 means the record stays proposed until the owner confirms;
- `append_only`: true when records of the kind are only added;
- `use`, on `status_update` only: when to write one.

Every other kind (an asset, place, reading, article, project, stage, step or category) has a row made from its spec: `kind`, `prefix`, `model` (the part of the store it belongs to), `fields` (a trailing `*` marks a required one), `statuses` when it has a status field, and `parents`, the kinds it may sit under.

Only Flynn writes a `mark`; its row is there so an agent can read them.

## Example

```
get {"ids": ["@kinds"]}
```

## See also

- [bug](../item-kind/bug.md): one kind's page, with its fields and statuses
- [create](../plan-op/create.md): make a record of a kind
- [get](../mcp-tool/get.md): how a lookup list is read
- [mark](../item-kind/mark.md): the record kind Flynn's highlights and notes use
