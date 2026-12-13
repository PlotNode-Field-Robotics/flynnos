---
id: import_asset
kind: plan-op
summary: Bring in an asset from another system without a duplicate
spec_hash: efef0a7494c5d9df
---

# import_asset

Brings in an asset from a source such as Home Assistant, Eero or Victron. A new one is created `unconfirmed`; one seen before only has its `seen_at` refreshed. Connectors may use it.

## What it needs

- `source`: a slug, like `ha`, `eero` or `victron`.
- `external_id`: the id in that system, 1 to 200 characters.
- `fields`: the asset's fields. A new asset needs `name`. It may not set `confirm`, `review` or `import`.
- `seen_at`: optional, now by default.

## What comes back

A `create` of an asset with `import {source, external_id, seen_at}` and `confirm` `unconfirmed`. If an asset already has the same source and id, or a hand-made one holds that id in `external_ids` for that source, an `update` of `import` is returned instead. `AS-009` keeps one live asset per source and id.

## When it fails

- `invalid_argument`: bad `source` or `external_id`, `fields` not an object, a reserved field set, no `fields.name` for a new asset, or an unknown property.

## Example

```json
{"op":"import_asset","source":"ha","external_id":"dev-4411","fields":{"name":"Chest freezer","type":"appliance"}}
```

## See also

- [assess](../plan-op/assess.md): the first look at an import
- [confirm](../plan-op/confirm.md): accept it
- [ignore](../plan-op/ignore.md): drop it from view
