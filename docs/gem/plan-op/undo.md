---
id: undo
kind: plan-op
summary: Reverse an earlier write by its receipt, within 15 minutes
spec_hash: 1bc828e30431ef16
---

# undo

Turns an earlier write into ordinary inverse ops, which are planned, previewed and applied like any others. Undoing an undo redoes it.

## What it needs

- `receipt`: the write's receipt, like `rc-12`. It is in the write's result under `data.ledger.receipt`, in `history`, and as `data.undo` in an `apply` result that can be undone.
- `reason`: optional, kept with the change.

It takes nothing else. Only the agent that made the write, with the same role, or the owner may undo it, and only for 15 minutes after the write. It goes in a plan, not in `apply` alone.

It covers `update` (set and unset), `move` (back to the parent before), `create` (each item it made is voided, its links taken away first, also a link you made on it since, which is not a change of the item; a link someone else made on it since is never detached by your undo: the undo is refused naming each `LK-n` and who made it, with ready `unlink` ops and then the `undo` to send; refused too when a field, the parent or the status changed since, or something sits under it or was said on it), `close`, `reopen`, `void` (the item comes back, then the links the void removed are made again), `tag`, `untag`, `link` and `unlink`. Comments are kept. It cannot undo a kind change, a claim or a settings write. A void that came with other changes to the item in the same write is refused whole: bring the item back with [unvoid](../plan-op/unvoid.md) and change the rest by hand.

## What comes back

A plan row for the undo with the inverse ops and the comments it `kept`. Each inverse op pins the item's current version, so a write that lands between plan and apply refuses the undo. The undo has its own receipt. A link the receipt made that someone already removed, or one it removed that someone made again, is not an error: that link is skipped and listed under `skipped` (`{"link":"LK-4","why":"..."}`) in the plan row, and the rest is undone. If nothing else is left, the refusal says why.

## When it fails

- `not_found`: no such receipt.
- `not_permitted`: you are neither its writer nor the owner.
- `illegal_state`: the write is more than 15 minutes old, or it was already undone (the answer names the undo's receipt; undo that one to bring the change back).
- `not_supported`: the receipt holds something undo does not cover. Nothing is undone.
- `conflict`: a field or tag changed after the write, so undo would revert someone else's change. It names the field and who changed it. `legal_next` then gives a ready `plan` with the ops that can still put back what nobody changed since (`partial: true`, each op pinned to the item's current version); the changed parts are left as they are. When nothing can go back it points at `get` instead.
- `invalid_argument`: a bad receipt id, an unknown key, or the same receipt twice in one plan.
- A rule can still judge an inverse op: undoing a field the owner set needs a `reason` (rule KR-001).

## Example

```
{"op":"undo","receipt":"rc-12","reason":"set the wrong status"}
```

## See also

- [plan](../mcp-tool/plan.md): preview the undo
- [update](../plan-op/update.md): an undoable write
- [history](../mcp-tool/history.md): where receipts are listed
