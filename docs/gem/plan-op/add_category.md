---
id: add_category
kind: plan-op
summary: Add a ticket category (a shelf tickets are filed on)
spec_hash: 63b5381073a81ab2
---

# add_category

Adds a ticket category, a shelf that tickets are filed on. It stands for a `create` of a category record.

## What it needs

- `code`: an area (`home`) or an area and a sub-category (`home.garden`). Lower-case letters, digits and hyphens, at most 40 each.
- `label`: the name people read, 1 to 80 characters.
- `parent`: optional, an area. With it, `code` may be just the sub part: `parent` `home` and `code` `garden` is `home.garden`. A `code` with a dot must start with `parent`.

## What comes back

The plan shows a created category. A code is used once, archived ones included (`TK-012`), and never changes (`TK-013`); to rename, update `label`.

## When it fails

- `invalid_argument`: a missing or bad `code` or `label`, the code `unsorted` (built in), or an unknown property. The reply lists the allowed ones.
- `illegal_state`: the category already exists. Use it or pick another code.
- `illegal_state` (`TK-011`): the area of a sub-category is not a live category. Use an area from `get @categories`.
- `not_permitted` (`TK-010`): a top-level area is the owner's. An agent adds `area.sub` under an existing area or asks the owner.

## Example

```json
{"op":"add_category","code":"garden","parent":"home","label":"Garden"}
```

## See also

- [archive_category](../plan-op/archive_category.md): hide a category
- [categories](../registry/categories.md): the list of categories
- [plan](../mcp-tool/plan.md): where ops are previewed
