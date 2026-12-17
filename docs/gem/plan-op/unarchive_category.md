---
id: unarchive_category
kind: plan-op
summary: Show a hidden ticket category again
spec_hash: 0656e0f7632cb9d1
---

# unarchive_category

Shows an archived category again, so tickets can be filed there. It stands for one `update` that sets `archived` false.

## What it needs

- `code`: the category, like `home.garden`.

## What comes back

One `update` of that category alone. Unhiding an area leaves its sub-categories hidden: show each one you want.

## When it fails

- `not_found`: no category with that code.
- `illegal_state`: it is not archived.
- `illegal_state` (`TK-011`): a sub-category whose area is still hidden.
- `not_permitted` (`TK-014`): showing an area is the owner's.
- `invalid_argument`: `code` missing, or an unknown property.

## Example

```json
{"op":"unarchive_category","code":"home.garden"}
```

## See also

- [archive_category](../plan-op/archive_category.md): hide one
- [categories](../registry/categories.md): the list of categories
