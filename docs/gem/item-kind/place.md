---
id: place
kind: item-kind
summary: A named place such as a garage, a room or a site, kept in one shared list
spec_hash: 15483bb5ed1aac45
---

# place

A place (`PL-n`) is where things are: the garage, the kitchen, the shed, a site. Places make one short shared list, so "where is it" has the same answer everywhere. A place is not an asset: use an `asset` for a thing you own and look after.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. Up to 80 characters. |
| `type` | `building`, `room`, `area`, `outdoor`, `vehicle` or `site` |
| `geo` | Where it is on a map: `{lat, lon, radius_m}`. `radius_m` is optional. Sensitive. |
| `ha_id` | `floor:<id>` or `area:<id>` in Home Assistant, up to 80 characters. The places import sets it so it never runs twice. |

Places nest: a `parent` of another place makes a room in a building, or a bench in a room. An asset is put in a place with `locate`, and tickets can be `about` a place as well as about an asset.

A plain `find` leaves places out unless `kinds` names them. `get @places` lists them all, with how many confirmed assets are in each.

## Example

```
{"op":"create","kind":"place","parent":"PL-1","fields":{"name":"Workbench","type":"area"}}
```

Then put an asset there: `{"op":"locate","asset":"AS-7","place":"PL-2"}`.

## See also

- [places](../registry/places.md): the list of places
- [asset](../item-kind/asset.md): a thing that can be in a place
- [reading](../item-kind/reading.md): a location is a kind of reading
- [locate](../plan-op/locate.md): say where an asset is
