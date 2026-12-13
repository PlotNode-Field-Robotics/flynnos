---
id: ignore
kind: plan-op
summary: Mark an asset as not worth tracking
spec_hash: 50ec7fcadd54728d
---

# ignore

Marks an asset ignored: it stays stored, so a re-import does not make it again, and it leaves plain reads. It stands for an `update` setting `confirm` to `ignored`. Owner and agents only.

## What it needs

- `id`: the asset, like `AS-20`.
- `reason`: required from an agent, optional for the owner (`AS-006`).
- `expected_version`: optional.

## What comes back

An `update` of `confirm`. To bring it back, update `confirm` to `unconfirmed`.

## When it fails

- `not_permitted`: an agent gave no `reason`.
- `not_found`: `id` is not a live asset.
- `illegal_state`: it is ignored already.
- `invalid_argument`: an unknown property.

## Example

```json
{"op":"ignore","id":"AS-20","reason":"a guest device, seen once"}
```

## See also

- [confirm](../plan-op/confirm.md): the opposite
- [import_asset](../plan-op/import_asset.md): where noise comes from
