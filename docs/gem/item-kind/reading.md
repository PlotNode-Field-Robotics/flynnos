---
id: reading
kind: item-kind
summary: One meter reading or one location reading of an asset, written once and never edited
spec_hash: a1d9cd2a31aba191
---

# reading

A reading (`RD-n`) is one measurement of an asset: what its odometer said, a battery voltage, or where it was. Readings are never edited or deleted (rule `AS-003`). A wrong one is fixed by writing a new reading that names it in `corrects`: reads then skip the old one, and the history keeps both. Use `add_meter` first to give the asset the meter you read.

## Fields

| Field | What goes in it |
|---|---|
| `asset` | Required. The asset read, like `AS-7`. It must be live. |
| `meter` | Required. One of the asset's meters, or `@location` for a location reading. |
| `value` | A number, or text for a text meter. None for `@location`. It must fit the meter's kind. |
| `unit` | The meter's unit. If you give it, it must match. |
| `at` | When it was read. Default is when it was recorded. It cannot be more than five minutes in the future. |
| `source` | Required. `{type, ref, receiver, rssi_dbm, snr_db}`. `type` is `manual`, `ha`, `saw`, `victron`, `photo`, `radio`, `import`, `device` or `agent`. `ref` is the source's own id. `receiver` is the asset that heard it, such as a radio. The last two are signal strength and signal to noise. |
| `place` | For `@location`: the place, like `PL-2`. It must be live. |
| `gps` | For `@location`: a fix, `{lat, lon, acc_m}`. Sensitive. |
| `note` | A short note, up to 300 characters |
| `blob` | A photo of the dial, as `blob:sha256:` and 64 hex digits |
| `confidence` | How sure the reading is, from 0 to 1 |
| `corrects` | The reading this one replaces. It must be of the same asset and meter (rule `AS-005`). |
| `reset` | `true` when a counter started again from zero. Counters only. |

A manual reading is a person's, or an agent's on their word: a connector may not call its reading `manual`, and an agent's location reading is never `manual` (it is `agent`, rule `AS-004`). Correcting a reading the owner made needs a short `reason` unless the owner does it (rule `AS-008`).

A location reading names a place, a gps fix, or both. The asset's `location` is worked out from them: a manual reading always sets it, a reading from a device moves it when its `confidence` is 0.8 or more, or when three disagreeing readings in a row name the same new place within 30 minutes. A reading with only a gps fix never moves it.

Plain `find` leaves readings out. List an asset's with `find {"queries":[{"kinds":["reading"],"filter":{"asset":"AS-7"}}]}`.

## Example

Readings cannot clash with anything, so `apply` takes them with no plan:

```
{"op":"record_meter","asset":"AS-7","meter":"odometer","value":104230}
```

A plain create of a reading works too:

```
{"op":"create","kind":"reading","fields":{"asset":"AS-7","meter":"odometer","value":104230,"source":{"type":"manual"}}}
```

To fix a wrong one, record again and name the old one: `{"op":"record_meter","asset":"AS-7","meter":"odometer","value":104320,"corrects":"RD-41"}`.

## See also

- [asset](../item-kind/asset.md): the thing being read
- [place](../item-kind/place.md): where a location reading puts it
- [record_meter](../plan-op/record_meter.md): write a meter reading
- [record_location](../plan-op/record_location.md): write a location from a radio, photo or device
- [locate](../plan-op/locate.md): say where an asset is
- [meters](../registry/meters.md): the latest reading of every meter
