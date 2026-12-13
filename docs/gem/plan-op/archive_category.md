---
id: archive_category
kind: plan-op
summary: Hide a ticket category so nothing new is filed there
spec_hash: 5992946eccec0cc5
---

# archive_category

Hides (archives) a category: pickers stop offering it and no ticket can be filed there. Nothing is deleted, and tickets already in it keep it.

## What it needs

- `code`: the category, like `home.garden` or `home`.

Archiving an area also archives its live sub-categories in the same step.

## What comes back

One `update` of the category, or one update of the area and each live sub-category, setting `archived` true.

## When it fails

- `not_found`: no category with that code. See `get @categories`.
- `illegal_state`: it is archived already.
- `not_permitted` (`TK-014`): hiding an area is the owner's. Anyone may hide an `area.sub`.
- `invalid_argument`: `code` missing, or an unknown property.

## Example

```json
{"op":"archive_category","code":"home.garden"}
```

## See also

- [unarchive_category](../plan-op/unarchive_category.md): show it again
- [add_category](../plan-op/add_category.md): make one
- [categories](../registry/categories.md): the list of categories
