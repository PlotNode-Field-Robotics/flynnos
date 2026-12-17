---
id: resolver
kind: settings
summary: The [resolver] part of the offline resolver config: which names it answers, with what address, and how hard it limits one caller
spec_hash: e85870c459ca3726
---

# resolver

The offline resolver is a tiny DNS server for the machine that runs FlynnOS (ARCADE). It answers only the Portal's own names, with the machine's address on your home network, so the Portal still opens at home when the internet is down. You would set it up once, then give the router its address as custom DNS. After that you touch it only when a Portal name or the machine's address changes.

It is off until you create its config file: the unit does not start without `/etc/flynnos/resolver.toml`. The file holds no secret. A wrong `address` sends the Portal's name to the wrong place for every device that uses it, so check it with `dig` from another machine on the network after any change. The resolver has its own file, apart from `flynnos.toml`, and reads it once when it starts. To change a setting: edit the file, check it with `flynnos-resolver check-config --config FILE`, then restart with `sudo systemctl restart flynnos-resolver.service`. A value that is not allowed stops it from starting, and the message names the key (as `resolver.listen`).

It is not a general DNS server and never forwards. Every other name gets `REFUSED`, which makes a client try the next resolver in its list, so the internet keeps working through the public resolver you put second.

## Example

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test", "files.example.test"]
"address" = "192.0.2.10"
"ttl_s" = 60
```

## Settings

### resolver.listen
<!-- gem: config-key/resolver.listen | 93519c25747e624a -->

Value: string, required: the address and port to answer on, such as 192.0.2.10:53 (ARCADE's LAN address); a wildcard address (0.0.0.0, ::) is refused, so it answers only on the interface the router is pointed at; port 53 needs CAP_NET_BIND_SERVICE, which the systemd unit grants to this one service

The address and port the resolver answers on. Required: the machine's address on your home network, with port 53. A wildcard (`0.0.0.0` or `::`) is refused, so it answers only on the interface the router points at and does not collide with the `127.0.0.53:53` stub of systemd-resolved. Port 53 is below 1024, so the shipped unit gives this one service the right to bind it as an unprivileged user. Reserve the machine's address in the router first, so it never changes. If something else already holds the port, the unit exits with the reason in the journal and retries every 5 seconds.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
```

### resolver.names
<!-- gem: config-key/resolver.names | 1b4e020ae1ad4e2a -->

Value: list of host names, required, 1 to 8: the names answered, such as ["portal.example.test"] (letters, digits, dashes, at least two labels, no wildcard); compared without regard to case, exact names only (a subdomain is not answered); everything else is refused

The host names the resolver answers, normally the same as the `hosts` of the Portal. Required: 1 to 8 names, each with at least two labels of letters, digits and dashes, no wildcard and no trailing dot. They are compared without regard to case and must match exactly, so `sub.portal.example.test` is not answered. Every other name, for any record type, gets `REFUSED`. A listed name asked for a record type the resolver does not hold (TXT, MX, HTTPS) gets an empty `NOERROR`, so clients do not stall.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test", "files.example.test"]
"address" = "192.0.2.10"
```

### resolver.address
<!-- gem: config-key/resolver.address | fb44184544d72006 -->

Value: IPv4 address, required: the A record for every name, ARCADE's LAN address (reserved in the router so it does not change)

The IPv4 address every listed name points to: the machine's address on your home network, the same one the router should keep reserved. Required. It is the A record in each answer, marked as coming from the authority, with `ttl_s` as its time to live.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
```

### resolver.address6
<!-- gem: config-key/resolver.address6 | 45bdf58c0f6fc887 -->

Value: IPv6 address, optional: the AAAA record for every name; without it an AAAA query for a configured name gets an empty (NOERROR) answer

An IPv6 address for the AAAA record of every listed name. Optional. Without it an AAAA question for a listed name gets an empty `NOERROR` answer ("no such record type") and the client uses the IPv4 address. Set it only if the machine really is reachable at that address from the home network: a wrong one sends devices that prefer IPv6 nowhere.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
"address6" = "2001:db8::10"
```

### resolver.ttl_s
<!-- gem: config-key/resolver.ttl_s | 0f32d1d2490f7bb4 -->

Value: whole seconds, default 60 (1 to 3600): the time to live on answers; short, because the address is ARCADE's and may change

How long, in seconds, a client may remember an answer. A whole number from 1 to 3600, default 60. It is short on purpose: the address belongs to the machine and may change, and clients then pick up a change within a minute. Raise it only if the address never changes.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
"ttl_s" = 300
```

### resolver.rate_per_s
<!-- gem: config-key/resolver.rate_per_s | 470f55811b57eeab -->

Value: queries a second per source address, default 20 (1 to 1000): a source over its rate is not answered at all; IPv6 sources count by /64

How many questions a second one source address may send. A whole number from 1 to 1000, default 20. A source over its rate gets no answer at all, because silence cannot be turned against someone else. IPv6 sources count by their /64. At most 4096 sources are tracked; once the table is full, new sources share one allowance. Nothing outside your network should reach the resolver, but a device gone wrong inside it cannot keep the machine busy.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
"rate_per_s" = 20
"burst" = 40
```

### resolver.burst
<!-- gem: config-key/resolver.burst | 0f62804b531ef982 -->

Value: queries a source may send at once before the rate applies, default 40 (1 to 1000)

How many questions one source may send at once before `rate_per_s` applies. A whole number from 1 to 1000, default 40. A phone opening the Portal asks for A, AAAA and HTTPS records for a few names together, so the default sits a little above that. Ordinary use is never held back while a flood still is.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
"burst" = 40
```

### resolver.tcp
<!-- gem: config-key/resolver.tcp | 6d7e8f551a0f4a16 -->

Value: true or false, default true: also answer on TCP (16 connections at once, 10 seconds each, up to 16 queries)

Whether the resolver also answers over TCP. `true` or `false`, default `true`. Over TCP it serves 16 connections at once, each for at most 10 seconds and 16 questions, with the same 512-byte packet limit and rate limit. Answers are small, so clients rarely need it, but a DNS server that cannot answer on TCP is broken by the standard, so leave it on.

```toml
[resolver]
"listen" = "192.0.2.10:53"
"names" = ["portal.example.test"]
"address" = "192.0.2.10"
"tcp" = true
```

## See also

- [flynnos-resolver](../command/flynnos-resolver.md): `run` and `check-config`
- [flynnosd.portal](../settings/flynnosd.portal.md): the `hosts` names the resolver should answer
