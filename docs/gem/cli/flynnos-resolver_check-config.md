---
id: flynnos-resolver check-config
kind: cli
summary: flynnos-resolver check-config --config FILE
spec_hash: 1c350343298ef649
---

# flynnos-resolver check-config

Checks the resolver's config file before you start the service, and prints one line. It binds nothing and sends nothing.

```
flynnos-resolver check-config --config /etc/flynnos/resolver.toml
```

```
ok: 1 name -> 192.0.2.10 on 192.0.2.10:53 (udp and tcp), ttl 60s, 20 queries/s per source (burst 40)
```

Exit 1 with the reason when something is wrong, for example `resolver.listen: a specific address, not 0.0.0.0 or :: (answer only on the LAN address)` or `resolver.names: a host name like portal.example.test (letters, digits, dashes, at least two labels)`. An unknown key stops the config, so a typo is never silently ignored.
