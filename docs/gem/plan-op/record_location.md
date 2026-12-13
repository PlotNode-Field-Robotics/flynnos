---
id: record_location
kind: plan-op
summary: Record where a radio, photo or device says an asset is
spec_hash: 4398b23d3c37c032
---

# record_location

Writes a location reading from a source that is not a person: a radio, a photo or a device. It stands for a `create` of a reading with meter `@location`.

## What it needs

- `asset`: the asset, like `AS-7`.
- `source`: where the fix came from, like `{"type":"radio","receiver":"AS-3","rssi_dbm":-87}`. Type `manual` is refused.
- `place`, `gps`: at least one. A GPS fix with no place never moves the asset.
- `at`, `note`, `blob`, `confidence`, `corrects`: optional.

## What comes back

A created reading. `apply` takes the op in `ops` with no plan. The asset's location follows the rule in [locate](../plan-op/locate.md): hints weigh less than a person's word.

## When it fails

- `invalid_argument`: `asset` or `source` missing, source type `manual` (use `locate`), neither `place` nor `gps`, or an unknown property.
- `not_found`: the asset is not live.

## Example

```json
{"op":"record_location","asset":"AS-7","place":"PL-3","confidence":0.6,"source":{"type":"radio","receiver":"AS-3","rssi_dbm":-87}}
```

## See also

- [locate](../plan-op/locate.md): a manual location
- [record_meter](../plan-op/record_meter.md): another kind of reading
