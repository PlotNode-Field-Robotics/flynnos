---
id: device
kind: item-kind
summary: item kind `device`
spec_hash: 0a7c56b3fec10f53
---

# device

A device (`DV-n`) is a record of a device the system talks to. It only describes it; the settings stay in the config file.

Fields: `name`*, `asset` (the asset it is), `plugin` (the device plugin that serves it), `config_id` (its id in the config file), `tags`.

Example: `{"op":"create","kind":"device","fields":{"name":"Shed inverter","plugin":"inverter","config_id":"shed-inv"}}`

Why: ties a thing in the config to the asset and the notes about it.
