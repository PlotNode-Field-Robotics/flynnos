---
id: device
kind: item-kind
summary: A record of a device the system talks to, linking it to its asset and its entry in the config file
spec_hash: 4b4c54046554e506
---

# device

A device (`DV-n`) is one of Flynn's machines: a Raspberry Pi, a Mac, a server, Home Assistant. Together these records are the device list that the [device](../mcp-tool/device.md) tool works from. Add, rename or change one like any other item. Nothing has to restart. A new machine gets here by the setup line, which the `device` tool's `list` shows; the whole way is in [add a device](../guide/add_a_device.md). When a machine is wiped for a new job, keep its record and change `job`: its notes and history stay.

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
| `port` | Its SSH port, 22 when left out |
| `login` | The login FlynnOS uses on it, `claude` when left out |
| `host_keys` | Its public SSH identity, up to 4, written by the setup line. FlynnOS then talks only to the machine that has it. Left out: the first contact is remembered. |
| `notes` | Anything odd about it |
| `tags` | Up to 20 short labels |

A device name may not be blank. If you create one whose name is close to an existing one, FlynnOS warns you.

## Example

```
{"op":"create","kind":"device","fields":{"name":"bench","job":"test bench","system":"Raspberry Pi OS","addresses":["bench.local"]}}
{"op":"update","id":"DV-3","expected_version":"v:1","set":{"job":"file server"}}
```

## See also

- [add a device](../guide/add_a_device.md): the setup line, saying yes, setting up again, retiring
- [device](../mcp-tool/device.md): run a command on one
- [asset](../item-kind/asset.md): the thing the device is
- [service](../item-kind/service.md): an outside service
- [devices](../registry/devices.md): the devices the system knows
