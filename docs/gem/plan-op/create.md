---
id: create
kind: plan-op
summary: Make a new item of any kind, optionally already closed, with a parent, links and a name for later ops
spec_hash: c2b588371dedae7c
---

# create

Makes a new item. It can also make it closed in the same step, so an issue that is already fixed takes one plan, not two.

## What it needs

- `kind`: the kind of record. `get @kinds` lists them with their fields.
- `fields`: the field values. The kind decides which are required (for a ticket, `subject`, at most 80 characters). Fields left out take the kind's defaults.
- `parent`: optional. An item id or a `$handle`. The kind must be allowed under that parent, and the parent must not be closed.
- `links`: optional list of `{"type":"blocks","to":"FT-2"}`. `to` is an item id or a `$handle`.
- `as`: optional name for the new item, like `$t`, so later ops of the same plan can reach it (`update`, `close`, `tag`, `untag`, `attach`, `link`, or as `parent`). Start with `$` and a letter, then letters, digits or `_`.
- `resolution`: optional. A resolution, or a done or canceled status in `fields`, closes the item as it is made. The kind's own rules pick the status and resolution, as `close` does. `resolution` may sit beside `fields` or inside them.

A plan may hold at most 50 creates and 100 links.

## What comes back

`plan` gives a row with the `fields` (secret values masked), `parent`, `handle` and `would_assign`, the id it expects to give. That id is advisory: another writer may take it first. After `apply`, `created` maps each `$handle` to its id and `created_ids` lists every new id.

A warning `likely_duplicate` names an open item of the same kind whose text is at least 60 percent alike. Check before you apply.

## When it fails

- `invalid_argument`: unknown `kind` (the fix lists the kinds), a missing required field, a wrong type, a kind that cannot sit under that parent, a handle used twice, or `resolution` given twice.
- `illegal_state`: the parent is closed. Reopen it or choose another.
- `not_found`: a `parent` or link target does not exist.
- A bad link (loop, wrong ends) is refused with the link's own code, such as `cycle`.
- A rule can refuse the create; the refusal lists its ids in `rules`.

## Example

```
{"op":"create","kind":"task","as":"$t","fields":{"subject":"order brackets"}}
```

Already fixed, in one step:

```
{"op":"create","kind":"bug","fields":{"subject":"gauge read zero","status":"fixed"}}
```

## See also

- [capture](../plan-op/capture.md): the cheap way to make an idea, with no plan
- [update](../plan-op/update.md): change it afterwards
- [link](../plan-op/link.md): relate two items
- [@kinds](../registry/kinds.md): every kind and its fields
