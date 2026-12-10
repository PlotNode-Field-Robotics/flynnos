---
id: asset
kind: item-kind
summary: item kind `asset`
spec_hash: 56e625e2a19da2c5
---

# asset

An asset (`AS-n`) is a thing you own and look after: the car, a charge controller, the freezer, a phone, a generator, FlynnOS's own hardware (F-008).

It has a `name`, an optional unique `handle` (`kia`), a `type` (vehicle, power, appliance, computer, network, phone, camera, generator, tool, home_system, property, software) and a `lifecycle` (in_service by default, stored, broken, retired, sold). Make, model, price, purchase and warranty dates and notes are optional. `serial`, `plate` and `external_ids` are sensitive: every read shows them as `•••` and no filter or text search can use them. A vehicle may carry `plate`, `tire_size` and `fuel`; a power asset `battery_profile`.

Assets nest with `parent` (a radio inside the truck: create it with `"parent":"AS-3"`). Tickets point at them with an `about` link, so "everything done to the car" is the asset's `log`.

An asset that is confirmed and has `show_in_ha` switched on (default off) becomes its own device in Home Assistant, in the area of the place it is in, with its lifecycle and its numeric meters; serial, plate, price, notes and map positions never go (see `flynnosd.ha_export.enabled`).

Every asset is `unconfirmed` until it is confirmed (`confirm`). Unconfirmed and ignored assets stay out of reads until a query filters on `confirm`, and the brief lists the unconfirmed ones under `review`.

Computed on every read, never stored: `meters` (the latest reading of each meter), `location` (where it is now, see `locate`) and `log` (tickets about it, newest first).

Examples:
- `{"op":"create","kind":"asset","fields":{"name":"Charge controller 2","type":"power","handle":"cc-2"}}`
- `find {"kinds":["asset"],"filter":{"confirm":"unconfirmed"}}`: the review queue.
- `get {"ids":["AS-7"],"view":"work"}`: fields plus meters, location and log.

Why: a thing is not a ticket. Keeping it as its own item lets meters, location and the maintenance history hang off one id.
