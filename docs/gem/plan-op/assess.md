---
id: assess
kind: plan-op
summary: Record how sure you are that an asset is real and right
spec_hash: 995bbc568c296d33
---

# assess

Records a confidence and a reason for an asset, usually an imported one. It stands for an `update` of the asset's `review`. Owner and agents only.

## What it needs

- `id`: the asset, like `AS-12`.
- `confidence`: a number from 0 to 1.
- `reason`: why, 1 to 300 characters kept. Required.
- `expected_version`: optional; the current version is used when left out.

## What comes back

An `update` that sets `review` to `{confidence, reason, by, at}`. Assess and `confirm` may go in one plan. A confidence of 0.9 or more lets an agent confirm it (`AS-002`). An agent cannot assess an asset it created itself (`AS-011`), nor can another name in the same session.

## When it fails

- `invalid_argument`: `confidence` not in 0 to 1, no `reason`, or an unknown property.
- `not_found`: `id` is not a live asset.

## Example

```json
{"op":"assess","id":"AS-12","confidence":0.95,"reason":"model and serial match the receipt"}
```

## See also

- [confirm](../plan-op/confirm.md): make it count
- [import_asset](../plan-op/import_asset.md): where unconfirmed assets come from
