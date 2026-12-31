---
id: link
kind: plan-op
summary: Say how two items relate, such as one blocking another
spec_hash: 3c3be6dbea108167
---

# link

Says how two items relate: "FT-1 blocks FT-2". A link is its own record (`LK-n`), stored once and read from both ends, so it changes neither item's version.

## What it needs

- `from`: an item id or a `$handle`. Not closed, unless a `close` in the same plan closes it (so a close as `duplicate` may take its `duplicates` link before or after it).
- `type`: the kind of link. The types a caller writes are `blocks`, `relates`, `duplicates`, `fixes` (ticket to ticket, but `relates` joins any two items), `supersedes`, `corrects` (any two items), `sparked`, `references`, `about`, `in_project`, `scheduled_as`, and the roadmap's `needs` and `tracks`. The parent is set with `move`, a file with `attach`, and `instance_of` is the server's.
- `to`: an item id or `$handle`, or something outside, like `url:https://example.test/manual`, `gh:` or `blob:`.
- `note`: optional text, 1 to 500 characters. `anchor`: optional, on `references` and `sparked` only, like `{"page":12}` or `{"quote":"- [ ] fix the gate latch"}` (the line of a note a ticket was made from).

No version is needed: a link commutes with other writers. "FT-1 is blocked by FT-2" is the same type with the ends swapped: `from` FT-2, `to` FT-1. `fixes` is a plain relation: closing the fix does not close the bug.

## What comes back

A plan row with `from`, `type` and `to` (and `unverified` for something outside). Asking for a link that is already there is not an error: the row says `no_change` and nothing is written. After `apply`, the answer names the link as sent (`linked FT-1 -> FT-2 (LK-3) as blocks`); a two-way `relates` link made by a `for_each` or in a create's `links` reads `<->`, which names no first end. A replayed `apply` gives only the `LK-n` ids. `get` lists the link under the item with its `LK-n`.

## When it fails

- `cycle`: a loop of `blocks`, or an item linked to itself.
- `invalid_argument`: an unknown type (the fix lists them), `parent` (use `move`), ends the type does not take, or a bad note or anchor.
- `not_permitted`: a type the server writes, like `instance_of`.
- `illegal_state`: the type allows only so many links from or to that item, and this would pass it. Unlink the old one in the same plan.
- `not_supported`: an id prefix that no plugin registered.
- `not_found`: an end that does not exist, or a `blob:` that was never uploaded.
- `illegal_state`: `from` was closed before this plan.
- `locked`: someone else claimed the item.

## Example

```
{"op":"link","from":"FT-1","type":"blocks","to":"FT-2"}
```

To something outside, with a note:

```
{"op":"link","from":"CDX-3","type":"references","to":"url:https://example.test/manual","note":"page 12","anchor":{"page":12}}
```

In the Portal this is **Add link** on a ticket's Links tab.

## See also

- [unlink](../plan-op/unlink.md): take one away
- [attach](../plan-op/attach.md): link a file
- [move](../plan-op/move.md): set the parent
