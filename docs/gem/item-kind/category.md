---
id: category
kind: item-kind
summary: A named area that tickets are filed under, either an area or an area.sub below it
spec_hash: 0d8465f88bd871e8
---

# category

A category (`CAT-n`) is a named area that tickets are filed under, such as `home` or `home.solar`. It is not a ticket: it has no statuses and cannot be closed. Each ticket has a `category` field that holds one of these codes, and `unsorted` until someone files it. Use `tags` instead for a loose label that anyone may invent.

## Fields

| Field | What goes in it |
|---|---|
| `code` | Required. `area` or `area.sub`. Each part is lower-case letters, digits and hyphens, starts with a letter or digit, and is at most 40 characters. It never changes. |
| `label` | Required. What people see, 1 to 80 characters. You may change it. |
| `archived` | `true` hides it: no new ticket may use it. Default is not archived. |

Codes are unique, and `unsorted` is built in, so it cannot be added. A ticket must use `unsorted` or the code of a live category that is not archived (rule `TK-005`).

## Example

`add_category` makes the record. With a `parent` the code is the parent, a dot and your code, so this adds `home.solar`:

```
{"op":"add_category","code":"solar","parent":"home","label":"Solar power"}
```

A plain create does the same:

```
{"op":"create","kind":"category","fields":{"code":"home.solar","label":"Solar power"}}
```

## Who may do what

- Anyone who writes may add a second-level category (`area.sub`). Only the owner adds a top-level area (rule `TK-010`). A second-level one needs its area to exist and be live (rule `TK-011`).
- Archiving a second-level category is open to owners and agents. Only the owner archives, unarchives, voids or restores an area (rule `TK-014`).
- `archive_category` on an area also archives its live second-level categories. `unarchive_category` brings back only the one you name, and a second-level one needs its area live.
- The code of a category never changes (rule `TK-013`). Change the label, or add a new one and archive the old one.
- Read the list with `get @categories`.

## See also

- [categories](../registry/categories.md): the list of categories
- [add_category](../plan-op/add_category.md): make one
- [archive_category](../plan-op/archive_category.md): hide one
- [unarchive_category](../plan-op/unarchive_category.md): show one again
- [task](../item-kind/task.md): a ticket that is filed under a category
