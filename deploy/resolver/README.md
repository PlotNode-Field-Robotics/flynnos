# The offline resolver

`flynnos-resolver` (Portal stage 1, FT-242) is a tiny DNS server for ARCADE. It answers only the Portal's own host names, with ARCADE's LAN address, so the Portal still opens at home when the internet is down (P8). The router lists it as its custom DNS, with a public resolver second.

- It answers an A record (and AAAA when `address6` is set) for the configured names only, compared without regard to case. A subdomain of a configured name is not answered.
- Every other question gets REFUSED. It is not a recursive resolver and never forwards anything, so it cannot leak a lookup and cannot be used to reach the internet. REFUSED (not NXDOMAIN) is deliberate: a client that is told "refused" tries the next resolver in its list, so the internet keeps working through the second, public resolver; NXDOMAIN would be taken as a final "no such name".
- Packets over 512 bytes are dropped unread. The parser is hand-written, follows compression pointers only backward (so a loop cannot form), and never panics on hostile input. A source over its rate (default 20 a second, burst 40) gets no answer at all; the table of sources is capped.
- Off by default: nothing installs it, and the unit does not start without `/etc/flynnos/resolver.toml`.

GEM: `flynnos-resolver run`, `flynnos-resolver check-config`, and the `resolver.*` config keys.

## Install on ARCADE

The binary ships in the ARCADE build (`arcade-build.yml`), and `scripts/arcade-update.sh` installs it to `/usr/local/bin` and restarts the unit when it exists. The unit is installed by hand, once:

1. Reserve ARCADE's LAN address in the router (it must not change), then create the user and the config:

   ```sh
   sudo useradd --system --no-create-home --shell /usr/sbin/nologin flynnos-resolver
   sudo install -m 0644 /dev/null /etc/flynnos/resolver.toml
   ```

   ```toml
   [resolver]
   listen = "192.0.2.10:53"                 # ARCADE's LAN address; never 0.0.0.0
   names = ["portal.example.test"]          # the Portal's host names (flynnosd [portal] hosts)
   address = "192.0.2.10"                   # what they point to: the same LAN address
   # address6 = "2001:db8::10"              # optional
   ```

   The file holds no secret, so mode 0644 is fine. Check it: `flynnos-resolver check-config --config /etc/flynnos/resolver.toml`.

2. Install and start the unit:

   ```sh
   sudo install -m 0644 scripts/flynnos-resolver.service /etc/systemd/system/
   sudo systemctl daemon-reload
   sudo systemctl enable --now flynnos-resolver.service
   ```

3. Test from another machine on the LAN: `dig @192.0.2.10 portal.example.test` answers with the address; `dig @192.0.2.10 example.com` says `REFUSED`.

## Port 53 and the one capability

Port 53 is below 1024, so a program needs `CAP_NET_BIND_SERVICE` to bind it. The unit gives exactly that, to this one service: `AmbientCapabilities=CAP_NET_BIND_SERVICE` with `CapabilityBoundingSet=CAP_NET_BIND_SERVICE` and `NoNewPrivileges=yes`, as its own unprivileged user. `flynnosd` and every other unit are unchanged, and `arcade-build.yml` fails if any other unit file names the capability. The resolver is its own binary and unit on purpose (not a `[portal.resolver]` section in `flynnosd`), so the daemon that holds the ledger never needs a network capability, and the resolver keeps answering while `flynnosd` restarts.

`listen` must be ARCADE's LAN address, not a wildcard. systemd-resolved's stub listens on `127.0.0.53:53`, which does not collide with the LAN address; if something else already holds port 53 on that address, the unit exits with the reason in the journal and retries every 5 seconds (the address can also be late at boot).

## The router

In the eero app, set custom DNS: first ARCADE's LAN address, second a public resolver. This is Flynn's step. The names in the zone must match the Portal host names, so that with the internet down the Portal's name still points at ARCADE. A client that cannot get an answer from the first resolver, or is refused, uses the second.
