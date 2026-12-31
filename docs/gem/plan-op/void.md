---
id: void
kind: plan-op
summary: Hide an item as a mistake; it is not erased
spec_hash: 5d20e87588a630cd
---

# void

Voids an item that should never have been made. It is hidden, not erased, and the history keeps it. For work that was real but is not going ahead, use `close`.

## What it needs

- `id`: the item. A closed item may be voided.
- `expected_version`: the `v` you read (see [update](../plan-op/update.md); `targets` and `where` work too).
- `unlink` (optional): `true` also removes the item's links to and from other items in the same write, each one recorded like an `unlink`. Its attachment links go too; the files stay stored.
- `note` (optional): the same as `reason`, so the word `close` takes works here too. Kept in the item's history, not written as a comment. Send `note` or `reason`, not both. In a `for_each` template the note takes no `{i}` or `{value}`.

## What comes back

A plan row with `open_children` (items under it that stay, with a hidden parent) and `dangling`, the links that stay stored until someone runs `unlink`. With `unlink`, the row lists the removed links under `unlinked` and an `unlink` row follows for each. Voiding a question ends the waits its `ask` set, as `close` does: the row lists them under `knock_ons`, `still_waiting` and `kept`. An agent's void of a question is refused (`locked`) when it would change a ticket another session has claimed; the owner is never refused. A warning `open_children` appears when there are open items under it, and a warning `void_is_final` once per plan says the item is hidden and how it comes back.

## When it fails

- `not_found`: no such item, or it is already voided.
- `conflict`, `version_required`, `locked`: as for `update`.
- A rule can refuse it; the refusal lists its ids in `rules`.
- A void is taken back by `undo` of its receipt, or by [unvoid](../plan-op/unvoid.md), within 15 minutes by the agent that made it, or by the owner any time.

## Example

```
{"op":"void","id":"FT-31","expected_version":"v:1","reason":"made twice by mistake"}
```

Void and drop its links in one write:

```
{"op":"void","id":"FT-31","expected_version":"v:1","unlink":true}
```

## See also

- [unvoid](../plan-op/unvoid.md): take a void back

- [close](../plan-op/close.md): finish real work
- [unlink](../plan-op/unlink.md): clear links left behind
