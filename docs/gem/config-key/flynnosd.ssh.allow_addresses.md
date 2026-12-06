---
id: flynnosd.ssh.allow_addresses
kind: config-key
summary: flynnosd config key `ssh.allow_addresses`
spec_hash: 0db7d7b877c2156b
---

# flynnosd.ssh.allow_addresses

`[ssh] allow_addresses` lists extra IPs or CIDRs the service may reach. The hardened systemd unit blocks all network except localhost; `flynnosd install` adds the devices' own addresses from `[[device]]` (IP literals, and host names resolved at that moment).

```toml
[ssh]
allow_addresses = ["192.168.1.0/24"]
```

Use it for a host name that does not resolve at install, or whose address may change. Run `flynnosd install` again after changing it: the unit is written once.
