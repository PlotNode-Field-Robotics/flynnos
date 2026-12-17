---
id: locate
kind: plan-op
summary: Say where an asset is, by hand
spec_hash: 4f9d89478b9be3d2
---

# locate

Writes a location reading: this asset is in this place. It stands for a `create` of a reading with meter `@location`. From the owner or a person it is source `manual` with confidence 1. From an agent it is the agent's own guess: source `agent`, with the `confidence` the op gives (0 to 1, default 0.8), and the location shows `confirmed: false` until a person locates it. Owner and agents only.

## What it needs

- `asset`: the asset, like `AS-7`.
- `place`: the place, like `PL-2`.
- `at`, `note`, `corrects`: optional, as in `record_meter`.
- `confidence`: optional, 0 to 1, for an agent's locate (default 0.8); a person's is always 1.

## What comes back

A created reading. `apply` takes the op in `ops` with no plan. The asset's computed `location` says `{place, since, source, confirmed, reading}`. The latest manual reading holds until a newer non-manual reading names another place with confidence 0.8 or more, or three non-manual readings in a row name it within 30 minutes (F-010).

## When it fails

- `invalid_argument`: `asset` or `place` missing, or an unknown property.
- `not_found`: the asset or the place is not live. Both are checked and both are named when both are wrong.

## Example

```json
{"op":"locate","asset":"AS-7","place":"PL-2"}
```

## See also

- [record_location](../plan-op/record_location.md): a location from a radio, photo or device
- [places](../registry/places.md): the list of places
