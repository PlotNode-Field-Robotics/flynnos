---
id: capture
kind: plan-op
summary: Write down an idea, bug, task or chore with only a subject; needs no plan
spec_hash: 59004bab81a0cd9d
---

# capture

Quick capture of an idea (or, with `kind`, a bug, task or chore): only a subject is needed. It cannot clash with anything, so `apply` takes it with no plan.

## What it needs

- `subject`: one line, at most 80 characters. Put the rest in `body`.
- `kind`: optional. `idea` (the default), `bug`, `task`, `chore` or `note`. Any other kind is refused and the fix lists them. `as` says the same (`"as":"note"`); `kind` and `as` that differ are refused.
- A note (FT-861) needs a `body` instead of a subject; a `subject` sent with no `body` is taken as the body. `title` and `for` (`flynn`, for an agent's note written for him) are optional. See [note](../item-kind/note.md).
- `body`, `tags`: optional.
- `category`: optional. A code (`area` or `area.sub`) that is live in `get @categories`, or `unsorted`.
- `priority`: optional. One of the kind's priorities.
- `parent`: optional. An existing item id (not a `$handle`), of a kind that may hold this child, and not closed.

Only fields the kind really has are taken. Nothing else is allowed (a status or links need `create`, and so a plan).

The fields may sit at the top level or in a `fields` object, the same shape `create` takes. A field given in both places must have the same value; two different values are refused.

## What comes back

A plan row like the one `create` gives. After `apply`, `created_ids` holds the new id.

## When it fails

- `invalid_argument`: a field given twice with different values (top level and `fields`), no `subject`, a `subject` over 80 characters (the fix says to use `body`), an unknown kind, a `$handle` as `parent`, an unknown property, or a category that is not live.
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

Same, in the shape `create` uses:

```
{"op":"capture","fields":{"subject":"a light over the shed door"}}
```

## See also

- [create](../plan-op/create.md): the full form, with links and a status
- [apply](../mcp-tool/apply.md): takes a capture with no plan
- [idea](../item-kind/idea.md): the default kind
