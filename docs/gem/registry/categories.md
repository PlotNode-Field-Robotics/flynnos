---
id: @categories
kind: registry
summary: The ticket categories, with how many open tickets each holds
spec_hash: f954f1081f4a88fd
---

# @categories

The list of categories a ticket can have, each with its count of open tickets. Read it before you set `category` on a ticket.

## What comes back

`get {"ids":["@categories"]}` gives `default` (`unsorted`, used when a ticket has none), `unsorted_open` (open tickets with no category), `rules` (a one-line reminder) and `categories`. Each category has `code`, `label`, `id` (its record), `open` and, when they apply:

- `parent`: the area a sub-category sits under. A code is `area` or `area.sub`.
- `archived`: true when it was retired. `area_archived` flags a live category under an archived or missing area.
- `added_by`: who added it, shown only when the owner did not set the code.

Top-level areas belong to the owner. Agents may add `area.sub` with the [add_category](../plan-op/add_category.md) op.

## Example

```
get {"ids": ["@categories"]}
```

## See also

- [add_category](../plan-op/add_category.md): add a sub-category
- [archive_category](../plan-op/archive_category.md): retire one
- [tags](../registry/tags.md): the other list a ticket uses
- [get](../mcp-tool/get.md): how a lookup list is read
