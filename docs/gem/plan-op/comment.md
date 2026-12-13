---
id: comment
kind: plan-op
summary: Add a note to an item; it is never locked and changes nothing else
spec_hash: 057fa477d5ebcc7c
---

# comment

Adds a note to an item. Comments only append: they take no version, are never locked by a claim, and merge with any other writer.

## What it needs

- `id`: the item, a listed record such as a ticket. Registry records like categories take no comments.
- `body`: the note, 1 to 4000 characters, not blank.

A comment is not a plan op: `plan` refuses it and says how to comment. Send it one of two ways:

- the `comment` tool, with `id` and `body`, or `comments` (a list of up to 50 of `{id, body}`), and an `idempotency_key`;
- `apply` with `ops` holding only `comment` ops (up to 200) and an `idempotency_key`. Comments may not be mixed with other ops in one call.

A batch is all or nothing under one key.

## What comes back

Each comment gets an id like `cm-7` and the call a receipt. Read the comments with `get` and view `work`. `undo` keeps comments and lists them under `kept`.

## When it fails

- `invalid_argument`: an unknown key (a comment is `op`, `id`, `body`), an id that is not an item, a blank or too long body, or an item that takes no comments. One bad comment refuses the whole batch and names each.
- `not_found`: no such item.
- `invalid_argument` from `plan`: a comment is not a plan op. The fix shows the `comment` call.
- `not_supported`: comments mixed with other ops in `apply`.

## Example

```
{"ops":[{"op":"comment","id":"FT-12","body":"Blocked on the schema; see FT-1."}],"idempotency_key":"k-aa11bb22"}
```

## See also

- [comment](../mcp-tool/comment.md): the tool
- [apply](../mcp-tool/apply.md): takes it inline
- [undo](../plan-op/undo.md): keeps comments
