---
id: flynnosd.ha_read.host
kind: config-key
summary: flynnosd config key `ha_read.host`
spec_hash: 2de190406aac54d7
---

# flynnosd.ha_read.host

The name or address of Home Assistant, on your LAN. flynnosd opens a plain `ws://` connection to it, like the MQTT export, so use a LAN name or address.

Example:

```toml
[ha_read]
host = "ha.example"
```

Required when `enabled` is true. Letters, digits and `. - _ :` only.

Why: Naming the host is a deliberate step. Plain `ws://` keeps TLS and OpenSSL out of the daemon for something that never leaves the house.
