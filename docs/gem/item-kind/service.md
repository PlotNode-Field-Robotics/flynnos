---
id: service
kind: item-kind
summary: An outside service the system relies on, with what it costs and the limit to watch
spec_hash: 70f066c2bc1eac7e
---

# service

A service (`SV-n`) is an outside service the system relies on, such as a host, a build service or an email sender, with what it costs and the limit to watch. FlynnOS is meant to stay inside free tiers, so each service's limit is written down where it can be checked. Use a `device` for a device on your own network, and an `asset` for a thing you own.

## Fields

| Field | What goes in it |
|---|---|
| `name` | Required. The service, up to 120 characters. |
| `provider` | Who runs it, up to 80 characters |
| `url` | Its address, up to 300 characters |
| `plan` | `free`, `paid` or `none` |
| `limit_note` | The free-tier limit to watch, up to 300 characters |
| `tags` | Up to 20 short labels |

A service name may not be blank. If you create one whose name is close to an existing one, FlynnOS warns you.

## Example

```
{"op":"create","kind":"service","fields":{"name":"Example hosting","plan":"free","limit_note":"100 builds a month"}}
```

## See also

- [device](../item-kind/device.md): a device the system talks to
- [asset](../item-kind/asset.md): a thing you own
