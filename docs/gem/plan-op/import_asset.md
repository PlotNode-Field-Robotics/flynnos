---
id: import_asset
kind: plan-op
summary: plan/apply op `import_asset` (assets plugin)
spec_hash: efef0a7494c5d9df
---

# import_asset

Brings an asset in from another system (Home Assistant, Eero, Victron) without making a duplicate.

`{"op":"import_asset","source":"ha","external_id":"<device id>","fields":{"name":"Chest freezer","type":"appliance"}}`

- New: a create of an `unconfirmed` asset with `import {source, external_id, seen_at}`.
- Seen before (same source and external id): only `import.seen_at` is updated; no second asset.

An asset made by hand whose `external_ids` already hold this id for the source (`ha` -> `ha_device`, `victron`, `saw` -> `saw_instrument`, `eero`) is matched too. CLU `AS-009` keeps one live asset per source and id, under the writer lock, so two imports at once cannot both create.

`seen_at` defaults to now. An import cannot set `confirm`, `review` or `import` itself. Connectors may call it.

Why (F-008): every import arrives unconfirmed for Claude's first pass and the owner's approval, and re-running an import must be safe.
