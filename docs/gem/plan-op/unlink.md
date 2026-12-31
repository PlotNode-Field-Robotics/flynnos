---
id: unlink
kind: plan-op
summary: Take a link away, by its LK number or by its ends
spec_hash: ad4548c8c8086628
---

# unlink

Takes a link away. Both items stay as they are, and the history keeps that the link was there.

## What it needs

Either:

- `link`: the record, like `LK-4`. `get` lists each link's `LK-n`. This also clears a dangling link, one whose other end was voided. Send nothing else with it.

Or the ends:

- `id` (or `from`, the word `link` uses): the end the link starts at. For `relates` either end will do. Send one of the two.
- `type`: the link type.
- `to`: the other end.

No version is needed, because a link is never changed, only added or removed, and adding or removing one leaves both items' `v` as it was. The ends form may still send `expected_version` for `id`: it is checked as for a `link`, and a stale one is a `conflict`, never ignored. The `link` form takes none. The ends form takes `targets` and `where` like [update](../plan-op/update.md).

## What comes back

A plan row with the `link` (or `id`, `type`, `to`) removed; the ends form names the `link` too when it is stored. The same `LK-n` twice in one plan is removed once, with a `duplicate_op` warning. After `apply`, the link no longer shows in `get`, and undo can put it back as a new `LK-n`.

## When it fails

- `not_found`: no such link, or the item has no link of that type to `to`.
- `conflict`: someone else removed the link first, or the `expected_version` sent with the ends form is stale.
- `illegal_state`: the item is closed (the ends form).
- `locked`: someone else claimed the item.
- A rule may need the link to stay (a maintenance ticket keeps one `about` link to an asset); the refusal says so.

To take an item out of its parent use `move` with `"parent":null`, and for a file use `detach`.

## Example

```
{"op":"unlink","link":"LK-4"}
```

By its ends:

```
{"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"}
```

In the Portal this is the **x** beside a link on a ticket's Links tab.

## See also

- [link](../plan-op/link.md): make one
- [detach](../plan-op/detach.md): the same for files
- [void](../plan-op/void.md): leaves dangling links
