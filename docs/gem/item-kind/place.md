---
id: place
kind: item-kind
summary: item kind `place`
spec_hash: e204dda802beb5b9
---

# place

A place (`PL-n`) is where things are: Garage, Kitchen, Shed, a site. It is a simple shared list, not an asset.

Fields: `name`, `type` (building, room, area, outdoor, vehicle, site) and an optional `geo` (sensitive: latitude, longitude, radius). Places nest with `parent` (a room in a building). Read the list with `get @places`; plain `find`s leave places out unless `kinds` names them.

Examples:
- `{"op":"create","kind":"place","fields":{"name":"Garage","type":"building"}}`
- `{"op":"create","kind":"place","parent":"PL-1","fields":{"name":"Workbench","type":"area"}}`
- `{"op":"locate","asset":"AS-7","place":"PL-2"}` puts an asset there.

Why: one short list of places keeps "where is it" answers the same everywhere, and tickets can be `about` a place as well as an asset.
