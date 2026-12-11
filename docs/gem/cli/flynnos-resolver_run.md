---
id: flynnos-resolver run
kind: cli
summary: flynnos-resolver run --config FILE
spec_hash: cdd9e8bd65181d35
---

# flynnos-resolver run

Runs the offline resolver on ARCADE: a tiny DNS server that answers only the Portal's own host names, with ARCADE's LAN address, so the Portal still opens at home when the internet is down. The router lists it as its custom DNS, with a public resolver second.

```
flynnos-resolver run --config /etc/flynnos/resolver.toml
```

```toml
[resolver]
listen = "192.0.2.10:53"            # ARCADE's LAN address; never 0.0.0.0
names = ["portal.example.test"]     # the Portal's host names
address = "192.0.2.10"              # the A record they point to
```

With that config, `dig @192.0.2.10 portal.example.test` answers `192.0.2.10`, and `dig @192.0.2.10 example.com` answers `REFUSED`: it is not a recursive resolver and never forwards a question anywhere, so a client moves on to the next resolver in its list.

A packet over 512 bytes is dropped, a garbled or looping packet gets at most a small error, and a source over its rate gets no answer at all. It binds the port itself (port 53 needs CAP_NET_BIND_SERVICE, which `scripts/flynnos-resolver.service` grants to this one service and nothing else); see `deploy/resolver/README.md` for the install. Exit 1 with the reason if the settings are wrong or the address cannot be bound.

Why: the Portal's name is a public DNS name that points at ARCADE's LAN address. With the internet down, the router cannot look it up, so at home the Portal would not open (P8). This answers just that name, locally.
