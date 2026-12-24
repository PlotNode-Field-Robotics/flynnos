---
id: device
kind: item-kind
summary: A record of a device the system talks to, linking it to its asset and its entry in the config file
spec_hash: b0ff6f5cbc618486
---

# device

A device (`DV-n`) is one of Flynn's machines: a Raspberry Pi, a Mac, a server, Home Assistant, or a screen (a TV with the FlynnOS TV app). Together these records are the device list that the [device](../mcp-tool/device.md) tool works from. Add, rename or change one like any other item (a ready device's address, login and host keys only by a new join, see below). Nothing has to restart. A new machine gets here by the setup line, which the `device` tool's `list` shows; the whole way is in [add a device](../guide/add_a_device.md). When a machine is wiped for a new job, keep its record and change `job`: its notes and history stay.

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
| `port` | Its SSH port, 22 when left out; for a screen, the TV app's port |
| `login` | The login FlynnOS uses on it, `claude` when left out. Not on a screen. |
| `host_keys` | Its public SSH identity, up to 4, written by the setup line. FlynnOS then talks only to the machine that has it. Left out: the first contact is remembered. Not on a screen. |
| `screen_pin` | Only on a screen: its TLS certificate SHA-256, 64 lower-case hex characters, so FlynnOS can tell it from any other. A screen without one cannot be approved. |
| `ha_entity` | Only on a screen: its Home Assistant media player (`media_player.` and lower-case letters, digits and underscores). A screen without one cannot be approved. |
| `notes` | Anything odd about it |
| `always_on` | `true` for a machine that should always be on. Only such a device can be `down`; left out means no. See below. |
| `tags` | Up to 20 short labels |

Only Flynn makes a screen `ready`: on the Portal's Devices page, behind his passkey, for a new screen and for the same screen set up again. Anyone else's write that leaves a screen `ready` (a create, an update, a kind change, a close, a reopen or an undo; closed or voided records count too) is refused, unless it was a ready screen before and its `reach`, `screen_pin`, `ha_entity`, `addresses` and `port` stay as they were while it stays `ready`. Anyone may change those in an update that also takes the screen out of `ready` (`state` `waiting` or `retired`); it then waits for Flynn again. Nobody but Flynn turns a ready device into a screen or a ready screen into anything else, another kind included (rule `RC-040`). Closing, reopening or voiding a ready screen is anyone's, and so is undoing that: it comes back as the same screen. A ready screen always has its `screen_pin` and `ha_entity`; a pin and a player are only on a screen, and a screen has no `login` or `host_keys` (rule `RC-041`, checked on the whole record after each write).

Only Flynn makes an SSH device `ready` too: his yes to a waiting device, in a chat (the `device` tool's `accept`) or on the Portal. No plan makes a device `ready`, not even with the same change the accept makes; nobody else creates a device as `ready`, changes a ready device's `addresses`, `login`, `host_keys` or `port` while it stays `ready`, or voids a ready device (rule `RC-042`). The one other write that keeps a device `ready` with a new identity is the accept with `replaces`: the same device set up again, its waiting record voided in the same step. For a new address or host key, run the setup line on the machine again (or set `state` `waiting` with the new details) and ask Flynn. Name, job, system, notes and tags stay anyone's, and so do closing and retiring.

A device name may not be blank. If you create one whose name is close to an existing one, FlynnOS warns you.

## Always on

A device marked `always_on` that has not answered for five minutes is `down`: Devices says so, Home counts it, and one question for Flynn is raised, which closes by itself when the device answers again. Home Assistant gets it too: the watched address of the same machine reads `down`, or the device has an entry of its own. A device whose login is silent while a watched address of it answers is on: it reads up ("login not answering"), is never `down` and is not asked about. A device without the mark that does not answer is only `off`. A device not looked at yet, or not for six minutes, is unknown. Set or remove the mark like any other field; the device's access does not change: `{"op":"update","id":"DV-3","expected_version":"v:1","set":{"always_on":true}}`.

## Example

```
{"op":"create","kind":"device","fields":{"name":"bench","job":"test bench","system":"Raspberry Pi OS","addresses":["bench.local"],"state":"waiting"}}
{"op":"update","id":"DV-3","expected_version":"v:1","set":{"job":"file server"}}
{"op":"create","kind":"device","fields":{"name":"hall tv","reach":"screen","addresses":["192.0.2.60"],"port":8765,"screen_pin":"<64 hex>","ha_entity":"media_player.hall_tv"}}
```

## See also

- [add a device](../guide/add_a_device.md): the setup line, saying yes, setting up again, retiring
- [device](../mcp-tool/device.md): run a command on one
- [asset](../item-kind/asset.md): the thing the device is
- [service](../item-kind/service.md): an outside service
- [devices](../registry/devices.md): the devices the system knows
