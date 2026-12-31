---
id: asset
kind: item-kind
summary: A thing you own and look after, with its meters, where it is now and the work done to it
spec_hash: 075668836a19b059
---

# asset

An asset (`AS-n`) is a thing you own and look after: the truck, a charge controller, the freezer, a phone, FlynnOS's own hardware. Use an asset when the thing needs a history: its meters, where it is, the upkeep done to it. Use a `place` for where things are, and a `device` for a record of a device FlynnOS talks to.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. What people call it, up to 120 characters. |
| `handle` | A short unique name such as `kia` or `cc-2`: lower-case letters, digits and hyphens, up to 40. Two live assets cannot share one (rule `AS-001`). |
| `type` | `vehicle`, `power`, `appliance`, `computer`, `network`, `phone`, `camera`, `generator`, `tool`, `home_system`, `property`, `software`, `tv`, `furniture`, `trailer`, `drone`, `battery`, `solar_panel` or `other` (use `other` when none fits) |
| `lifecycle` | `in_service` (the default), `stored`, `broken`, `retired` or `sold` |
| `make`, `model` | The maker and the model, up to 100 characters each |
| `serial` | The serial number. Sensitive. |
| `purchase_date`, `warranty_end` | When it was bought and when the warranty ends. A date, or a date with a time and offset. |
| `price` | What it cost, as `{"amount":"250.00","currency":"USD"}` |
| `notes` | The longer text, in Markdown, up to 16,384 characters |
| `external_ids` | Its ids in other systems, with these keys: `ha_device`, `victron`, `saw_instrument`, `mac`, `vin`, `eero`. Sensitive. |
| `confirm` | `unconfirmed` (the default), `confirmed` or `ignored` |
| `import` | `{source, external_id, seen_at}`: where an importer found it. Set by `import_asset`, and sensitive. |
| `review` | `{confidence, reason, by, at}`: how sure an assessment was, from 0 to 1. Set by `assess`. |
| `meter_defs` | Its meters, up to 30, each `{name, unit, kind}`. Add them with `add_meter`. |
| `checked` | When the owner last confirmed it, and the version he saw. A serial, plate or VIN written after that by anyone else waits for him again. Only the owner writes it (rule `AS-012`). |
| `show_in_ha` | `true` shows it as a device in Home Assistant. Default is off, and only the owner may switch it on (rule `AS-010`). |
| `plate`, `tire_size` | For a `vehicle` or a `trailer`. `plate` is sensitive. Another type is refused. |
| `fuel` | For a `vehicle` only |
| `battery_profile` | For a `power` or `battery` asset, up to 200 characters. A `battery` is the pack itself; `power` is the gear that charges, converts or feeds it. |
| `tags` | Up to 20 short tags (lower-case letters, digits, hyphens). The `tag` and `untag` ops work on them. |

Sensitive fields show as `•••` in every read, and no filter or text search can use them.

A `create` also takes `vin` as a plain field: it is stored as `external_ids.vin`, beside the other ids. A different VIN given in both places is refused.

Assets nest: give a child a `parent` of another asset, such as a radio inside the truck. Tickets point at an asset with an `about` link, so everything done to the truck is the truck's `log`.

Worked out on every read, never stored: `meters` (the latest reading of each meter), `location` (where it is now, see `locate`) and `log` (the ten most recently changed items with an `about` link to it).

## Review

An asset you add yourself in the Portal is confirmed as it is made. Any other asset is `unconfirmed` until someone confirms it, and an import always arrives unconfirmed. The answer of the `apply` that adds one warns `waits_for_confirm`, with the page's `url`. Unconfirmed and ignored assets stay out of reads until a query filters on `confirm`. The brief lists the unconfirmed ones as `review`, most confident first.

The asset's page says who confirmed it: you, or an agent by name.

- `assess` records a confidence from 0 to 1 and needs a `reason`.
- `confirm` is for the owner, or for an agent whose assessment says 0.9 or more (rule `AS-002`); the one exception is your own new asset in the Portal. An agent never assesses or confirms an asset it created itself, under any name used in the session that made it, unless the owner or a person wrote the review (rule `AS-011`); an import is not the agent's own. A connector can never assess or confirm (rule `AS-007`).
- `ignore` needs a short `reason` unless the owner does it (rule `AS-006`).

## Example

```
{"op":"create","kind":"asset","fields":{"name":"Charge controller 2","type":"power","handle":"cc-2"}}
```

Add a meter, then record a reading against it:

```
{"op":"add_meter","id":"AS-7","name":"run-hours","unit":"h","kind":"counter"}
```

## Home Assistant

A confirmed asset with `show_in_ha` on becomes its own device in Home Assistant, in the area of the place it is in, with its lifecycle and its numeric meters. Serial, plate, price, notes and map positions never go. The setting `flynnosd.ha_export.enabled` turns the publisher on.

## See also

- [place](../item-kind/place.md): where an asset is
- [reading](../item-kind/reading.md): one meter reading or one location reading
- [maintenance](../item-kind/maintenance.md): upkeep of an asset
- [device](../item-kind/device.md): a device FlynnOS talks to
- [add_meter](../plan-op/add_meter.md): give an asset a meter
- [assess](../plan-op/assess.md): say how sure you are that an asset is real
- [import_asset](../plan-op/import_asset.md): bring one in from another system
