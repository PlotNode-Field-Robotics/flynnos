---
id: device
kind: item-kind
summary: A record of a device the system talks to, linking it to its asset and its entry in the config file
spec_hash: 312b9e99c9f8fba7
---

# device

A device (`DV-n`) is one of Flynn's machines: a Raspberry Pi, a Mac, a server, Home Assistant, or a screen (a TV with the FlynnOS TV app). Together these records are the device list that the [device](../mcp-tool/device.md) tool works from. Add, rename or change one like any other item. Nothing has to restart. A new machine gets here by the setup line, which the `device` tool's `list` shows; the whole way is in [add a device](../guide/add_a_device.md). When a machine is wiped for a new job, keep its record and change `job`: its notes and history stay.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. The device, up to 120 characters. |
| `asset` | The asset it is, like `AS-4` |
| `plugin` | The device plugin that serves it: lower-case letters, digits and hyphens, up to 40 |
| `config_id` | Its id in the config file, in the same form as `plugin` |
| `job` | What it is for right now |
| `system` | What it runs |
| `state` | `waiting` until Flynn says yes (in the Portal behind a passkey check, or in a chat), then `ready`. `retired` ends access. Starts as `waiting`. |
| `addresses` | Up to 8 host names or IP addresses, tried in order. Put the network name first. |
| `reach` | `ssh` (the default) or `screen`: a TV with the FlynnOS TV app. A screen only shows things; it runs no commands and takes no files, and FlynnOS does not reach it over SSH. |
| `port` | Its SSH port, 22 when left out; for a screen, its app port (8765) |
| `login` | The login FlynnOS uses on it, `claude` when left out |
| `host_keys` | Its public SSH identity, up to 4, written by the setup line. FlynnOS then talks only to the machine that has it. Left out: the first contact is remembered. |
| `screen_pin` | A screen's TLS certificate SHA-256, 64 lower-case hex characters. The TV app writes it to the device log when pairing opens and FlynnOS reads it over ADB; it then talks only to the screen with that certificate. A screen without one cannot be approved. |
| `ha_entity` | A screen's Home Assistant media player (`media_player.` and lower-case letters, digits and underscores), used to wake it and reach it over ADB |
| `notes` | Anything odd about it |
| `tags` | Up to 20 short labels |

A device name may not be blank. If you create one whose name is close to an existing one, FlynnOS warns you.

## Example

```
{"op":"create","kind":"device","fields":{"name":"bench","job":"test bench","system":"Raspberry Pi OS","addresses":["bench.local"]}}
{"op":"update","id":"DV-3","expected_version":"v:1","set":{"job":"file server"}}
{"op":"create","kind":"device","fields":{"name":"hall tv","reach":"screen","addresses":["192.0.2.60"],"port":8765,"screen_pin":"<64 hex>","ha_entity":"media_player.hall_tv"}}
```

## See also

- [add a device](../guide/add_a_device.md): the setup line, saying yes, setting up again, retiring
- [device](../mcp-tool/device.md): run a command on one
- [asset](../item-kind/asset.md): the thing the device is
- [service](../item-kind/service.md): an outside service
- [devices](../registry/devices.md): the devices the system knows
