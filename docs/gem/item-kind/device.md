---
id: device
kind: item-kind
summary: A record of a device the system talks to, linking it to its asset and its entry in the config file
spec_hash: 0a7c56b3fec10f53
---

# device

A device (`DV-n`) is a record of a device the system talks to, such as an inverter or a sensor. It only describes the device: its settings stay in the config file. The record ties the thing in the config to the asset and the notes about it. Use an `asset` for the thing itself, with its meters and history, and a `service` for something outside your own network.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. The device, up to 120 characters. |
| `asset` | The asset it is, like `AS-4` |
| `plugin` | The device plugin that serves it: lower-case letters, digits and hyphens, up to 40 |
| `config_id` | Its id in the config file, in the same form as `plugin` |
| `tags` | Up to 20 short labels |

A device name may not be blank. If you create one whose name is close to an existing one, FlynnOS warns you.

## Example

```
{"op":"create","kind":"device","fields":{"name":"Shed inverter","plugin":"inverter","config_id":"shed-inv"}}
```

## See also

- [asset](../item-kind/asset.md): the thing the device is
- [service](../item-kind/service.md): an outside service
- [devices](../registry/devices.md): the devices the system knows
