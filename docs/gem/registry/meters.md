---
id: @meters
kind: registry
summary: Every asset's meters with the latest value, and how readings work
spec_hash: 6610d25edd1438b3
---

# @meters

The meters of every asset (an odometer, a battery level) with the latest value of each, and the rules for recording a reading. Read it before you record anything.

## What comes back

`get {"ids":["@meters"]}` gives:

- `meters` and `count`: one row per meter with `asset`, `name`, `unit`, `kind` and `latest`, the newest reading's value when there is one.
- `units`, `kinds` and `sources`: the allowed units, meter kinds and reading sources.
- `location`: the location meter's name and the rule. A manual location reading holds until a newer one names another place with enough confidence, or three in a row name it within the time window. It also has `min_confidence`, `streak` and `window_min`.
- `auto_confirm_min`: the least confidence at which a non-owner may confirm an asset.
- `record`: a ready-made `record_meter` call.

## Example

```
get {"ids": ["@meters"]}
```

## See also

- [record_meter](../plan-op/record_meter.md): record a reading
- [add_meter](../plan-op/add_meter.md): give an asset a meter
- [places](../registry/places.md): where assets are
