---
id: capture
kind: plan-op
summary: Write down an idea, bug, task or chore with only a subject; needs no plan
spec_hash: f8b21de02fee6217
---

# capture

Quick capture of an idea (or, with `kind`, a bug, task or chore): only a subject is needed. It cannot clash with anything, so `apply` takes it with no plan.

## What it needs

- `subject`: one line, at most 80 characters. Put the rest in `body`.
- `kind`: optional. `idea` (the default), `bug`, `task` or `chore`. Any other kind is refused and the fix lists these four.
- `body`, `tags`: optional.
- `category`: optional. A code (`area` or `area.sub`) that is live in `get @categories`, or `unsorted`.
- `priority`: optional. One of the kind's priorities.
- `parent`: optional. An existing item id (not a `$handle`), of a kind that may hold this child, and not closed.

Only fields the kind really has are taken. Nothing else is allowed (a status or links need `create`, and so a plan).

## What comes back

A plan row like the one `create` gives. After `apply`, `created_ids` holds the new id.

## When it fails

- `invalid_argument`: no `subject`, a `subject` over 80 characters (the fix says to use `body`), an unknown kind, a `$handle` as `parent`, an unknown property, or a category that is not live.
- `illegal_state`: the `parent` is closed.
- `not_found`: the `parent` does not exist.

## Example

```
{"op":"capture","subject":"a light over the shed door"}
```

With more:

```
{"op":"capture","subject":"crash on save","kind":"bug","body":"happens after a long edit","tags":["editor"],"category":"home.solar","priority":"high","parent":"FT-12"}
```

## See also

- [create](../plan-op/create.md): the full form, with links and a status
- [apply](../mcp-tool/apply.md): takes a capture with no plan
- [idea](../item-kind/idea.md): the default kind
