---
id: flynnos-resolver
kind: command
summary: The tiny home DNS server that keeps the Portal's name working when the internet is down
spec_hash: cabf0347fd2b1789
---

# flynnos-resolver

`flynnos-resolver` is a tiny DNS server on the FlynnOS machine that answers only the Portal's own host names, with the machine's address on your home network. The Portal's name is a public DNS name that points at that home address. When the internet is down your router cannot look it up, so at home the Portal would not open. With this resolver the router asks it first, and the Portal still opens. You set it up once, and touch it again only if the Portal's name or the machine's address changes.

Think before you point your whole network at it. It answers nothing but the names you list, and it never forwards a question: for every other name it answers `REFUSED`, so a client moves on to the next resolver in its list. Set the router's custom DNS to this resolver first and a public resolver second, or ordinary web browsing breaks when this one is down.

It has its own settings file in TOML, whose path you pass with `--config`. The file has one `[resolver]` part. Settings are read when the service starts, so after a change run `check-config`, then restart the service. A key it does not know stops the config, so a typo is never ignored. Port 53 needs a special permission, which `scripts/flynnos-resolver.service` gives to this one service and nothing else; `deploy/resolver/README.md` has the install. `--help` and `--version` work as usual. With no command it prints the usage and exits 2; a command it does not know prints the usage and exits 1.

## Commands

### flynnos-resolver run
<!-- gem: cli/flynnos-resolver run | cdd9e8bd65181d35 -->

Use: `flynnos-resolver run --config FILE`

Runs the resolver in the foreground, on UDP and (by default) TCP.

Changes: nothing on disk. It listens on the address and answers.

```
flynnos-resolver run --config /etc/flynnos/resolver.toml
```

```toml
[resolver]
listen = "192.0.2.10:53"            # the machine's home address; never 0.0.0.0
names = ["portal.example.test"]     # the Portal's host names, 1 to 8
address = "192.0.2.10"              # the A record they point to
```

Optional keys: `address6` (an IPv6 address, adds a AAAA record), `ttl_s` (1 to 3600, default 60), `rate_per_s` (queries a second from one source, 1 to 1000, default 20), `burst` (1 to 1000, default 40) and `tcp` (default `true`).

With that config, `dig @192.0.2.10 portal.example.test` answers `192.0.2.10`, and `dig @192.0.2.10 example.com` answers `REFUSED`. A listed name asked for a type it holds nothing for gets an empty, successful answer. A host name is letters, digits and dashes, at least two labels, no wildcard.

It is hard to misuse: a packet over 512 bytes, or one that is itself an answer, is dropped; a garbled packet gets at most a small error; a source over its rate gets no answer at all. If the settings are wrong or the address cannot be bound, it prints the reason and exits 1.

### flynnos-resolver check-config
<!-- gem: cli/flynnos-resolver check-config | 1c350343298ef649 -->

Use: `flynnos-resolver check-config --config FILE`

Checks the settings file before you start the service, and prints one line.

Changes: nothing, it only looks. It binds nothing and sends nothing.

```
flynnos-resolver check-config --config /etc/flynnos/resolver.toml
```

```
ok: 1 name -> 192.0.2.10 on 192.0.2.10:53 (udp and tcp), ttl 60s, 20 queries/s per source (burst 40)
```

When something is wrong it prints the reason and exits 1, for example `resolver.listen: a specific address, not 0.0.0.0 or :: (answer only on the LAN address)` or `resolver.names: a host name like portal.example.test (letters, digits, dashes, at least two labels)`.

## See also

- [flynnosd settings](../settings/flynnosd.portal.md): the Portal's host names live in `hosts`
