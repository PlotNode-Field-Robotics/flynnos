---
id: reopen
kind: plan-op
summary: Put a closed item back to the status it had before the close
spec_hash: e2b6fd332cc2ce80
---

# reopen

Opens a closed item again. A ticket goes back to the status it had before it was closed, or to the open status you name.

## What it needs

- `id`: the closed item.
- `expected_version`: the `v` you read (a reopen that moves the status too is one version) (see [update](../plan-op/update.md); `targets` and `where` work too, and `where` looks at closed items).
- `status` (optional): the open status to go back to, such as `backlog` or `doing`. It cannot be a finished or a waiting status: to make it wait, add an `update` that sets `status` and `waiting_on`.
- It takes no `resolution`.

## What comes back

A plan row with the item id and, when the kind moves it, the `status` change. For a ticket that is the status you named, else the one it had before the close. When that was a waiting status, or there is none, it is the kind's first open status (`todo`, or `backlog` where there is no `todo`).

## When it fails

- `illegal_state`: the item is not closed.
- `too_many`: a reopen that moves the status writes two history records, so about 127 fit in one plan (see [plan](../mcp-tool/plan.md)).
- `invalid_argument`: `status` is not an open, non-waiting status of the item's kind; the fix lists the ones it takes.
- `conflict`, `version_required`, `not_found`, `locked`: as for `update`.

## Example

```
{"op":"reopen","id":"FT-5","expected_version":"v:6"}
{"op":"reopen","id":"FT-5","expected_version":"v:6","status":"backlog"}
```

## See also

- [close](../plan-op/close.md): the other direction
- [update](../plan-op/update.md): version rules
