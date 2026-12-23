---
id: record_meter
kind: plan-op
summary: Record one meter reading of an asset
spec_hash: 460aaec8bdf5f2f2
---

# record_meter

Records one reading of one of an asset's meters. It stands for a `create` of a reading, and a reading is never changed: a wrong one is fixed by a new reading that `corrects` it.

## What it needs

- `asset`: the asset, like `AS-7`.
- `meter`: a meter the asset has (see `add_meter`). Not `@location`.
- `value`: the reading. It must fit the meter.
- `unit`: optional, the meter's unit by default.
- `at`: optional time of the reading, at most 5 minutes ahead of now.
- `source`: optional, like `{"type":"manual"}`. The default is `manual`, or `device` for a connector. A connector can never send `manual` (`AS-004`).
- `note`, `blob` (a photo of the dial), `confidence`: optional.
- `reset`: optional, true when a counter started again. Without it (or `corrects`), a counter value below the last reading is refused, earlier readings of the same plan included; a bare date is read in the home zone.
- `corrects`: optional, the reading this one fixes. It takes that reading's `at` unless it gives its own. A counter correction lower than the reading before it is stored with a `meter_went_backwards` warning.

## What comes back

A created reading. It only adds a record, so it cannot conflict with another writer, and `apply` takes it in `ops` with no plan.

## When it fails

- `invalid_argument`: `asset`, `meter` or `value` missing, the meter `@location` (use `locate` or `record_location`), or an unknown property.
- `not_found`: the asset is not live, or it has no such meter. The reply names the meters it has and shows the `add_meter` to send first.
- A rule refusal (`AS-004`, `AS-008`) when the value does not fit the meter, or when a correction of the owner's own reading has no `reason`.

## Example

```json
{"op":"record_meter","asset":"AS-7","meter":"odometer","value":104230}
```

## See also

- [add_meter](../plan-op/add_meter.md): declare a meter first
- [locate](../plan-op/locate.md): where an asset is
