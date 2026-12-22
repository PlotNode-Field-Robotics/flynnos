---
id: add_meter
kind: plan-op
summary: Declare a meter (name, unit, kind) on an asset
spec_hash: 1cd1139e21fb0b3f
---

# add_meter

Adds a meter to an asset: a name, a unit and a kind. Readings are checked against it. It stands for an `update` of the asset's `meter_defs`.

## What it needs

- `id`: the asset, like `AS-7`. `asset` is accepted for it, as on record_meter.
- `expected_version`: optional; the asset's current version is used when left out.
- `name`: a slug, like `odometer` or `runtime-hours`. `meter` is accepted for it, as on record_meter.
- `unit`: one of `mi`, `km`, `h`, `cycles`, `°C`, `%`, `V`, `kWh`, `text`.
- `kind`: `counter` (only goes up), `gauge` (up and down) or `text` (a fact such as firmware). A `text` meter has unit `text`, and only a text meter does.

## What comes back

An `update` that adds `{name, unit, kind}` to `meter_defs`. A counter reading lower than the last one is refused (`invalid_argument`) unless it says `reset: true` or `corrects`. Several in one plan build on each other: each sees the meters earlier ops of the plan added or unset.

## When it fails

- `invalid_argument`: a missing or bad `name`, `unit` or `kind`, a unit and kind that do not agree on `text`, or an unknown property.
- `not_found`: `id` is not a live asset.
- `illegal_state`: the asset already has a meter of that name.

## Example

```json
{"op":"add_meter","id":"AS-7","name":"odometer","unit":"mi","kind":"counter"}
```

## See also

- [record_meter](../plan-op/record_meter.md): record a reading on it
- [meters](../registry/meters.md): the meters in use
