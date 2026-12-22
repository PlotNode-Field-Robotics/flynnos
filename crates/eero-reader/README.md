# eero-reader

Read-only eero mesh reader for FlynnOS (decision F-050.4). It polls eero's
unofficial cloud API and publishes the mesh to Home Assistant over MQTT
discovery. It runs on ARCADE as a systemd service, not as an HA add-on,
because the eero session token must live only on ARCADE.

- API notes, sources and which fields are confirmed: `docs/design/eero-api.md`
- Reads only. No pausing, no reboot, no speed-test trigger. `allow_writes = true` is refused.
- HTTPS to eero uses `ureq` with rustls (ring provider, Mozilla roots compiled in via webpki-roots, no openssl, no system certificate store needed). MQTT is plain TCP to a LAN broker.
- Two ways to run it: the Home Assistant add-on (`addons/eero-reader`, login through the `login_identity` / `login_code` options, token in the add-on's `/data`), or a systemd service on ARCADE (below). Run only one.

## What it publishes

| Where | What |
|---|---|
| HA device "FlynnOS eero reader" | reader status (`ok`, `login_required`, `cloud_error`), last good poll |
| HA device "eero Network" | WAN status, WAN up, mesh status, total clients, last speed test (down, up, time; latency if eero sends it), the Topology sensor |
| one HA device per eero node | status, clients, backhaul (wired / wireless), mesh quality (bars), firmware |
| one `device_tracker` per client | home / not_home; attributes: name, mac, ip, maker, node, band, signal_dbm, signal_bars, connection_type, last_active, usage_down_mbps, usage_up_mbps, device_type, paused, profile, guest |
| retained topic `flynnos/network/topology` | the whole graph: `nodes`, `clients`, `edges` (client to node, node to node or gateway, gateway to `internet`) with signal, band and usage per edge. Capped at `topology_max_bytes` |
| `flynnos/eero/topology/attributes` | the same graph, capped at 16000 bytes, as attributes of the HA "Topology" sensor (HA keeps at most 16 KiB of attributes) |

Network, node and client entities are available only while both
`flynnos/eero/status` and `flynnos/eero/reader/availability` are `online`.
The first goes `offline` when the login is dead or after three failed polls in
a row, and comes back with the next good poll. The second is the process (last
will `offline`); the reader's own two sensors depend on it alone. A WAN state
or client presence eero does not report shows as unknown. The retained topology
topic is not gated: check its `updated` time.
Node edges marked `"inferred": true` mean eero did not say which node a node
hangs off, so it is drawn to the gateway.

## Install on ARCADE (once)

```sh
# 1. the binary (from `cargo build --release -p eero-reader`)
sudo install -m 0755 eero-reader /usr/local/bin/eero-reader

# 2. a user with no login, and the session file it owns (empty, mode 0600)
sudo useradd --system --no-create-home --shell /usr/sbin/nologin eero-reader
sudo install -d -m 0711 /etc/flynnos/keys          # skip if it exists
sudo install -m 0600 -o eero-reader -g eero-reader /dev/null /etc/flynnos/keys/eero-session

# 3. config (no secrets in it) and the unit
sudo install -m 0644 crates/eero-reader/dist/eero-reader.toml.example /etc/flynnos/eero-reader.toml
sudoedit /etc/flynnos/eero-reader.toml             # set [mqtt] host, username, password_file
sudo install -m 0644 crates/eero-reader/dist/eero-reader.service /etc/systemd/system/
```

The MQTT `password_file` must be readable by `eero-reader` (for example
`sudo install -m 0600 -o eero-reader /path/to/pw /etc/flynnos/keys/eero-mqtt-password`).

## Log in (Flynn runs this himself)

```sh
sudo -u eero-reader /usr/local/bin/eero-reader login --config /etc/flynnos/eero-reader.toml
```

1. It asks `Phone or email:`. Type the phone (with country code, `+1...`) or the email of an eero admin. Amazon sign-in accounts do not work.
2. eero sends a code by SMS or email. It asks `Verification code:`. Type it.
3. It prints `Logged in`, the number of networks on the account, and where the session is saved. The token is stored in `/etc/flynnos/keys/eero-session` (mode 0600) and is never printed.

Then check what eero sends (counts only, no names, MACs or IPs), and start it:

```sh
sudo -u eero-reader /usr/local/bin/eero-reader once --config /etc/flynnos/eero-reader.toml
sudo systemctl enable --now eero-reader
journalctl -u eero-reader -f
```

If eero ever drops the session the reader tries one refresh, then sets the
"Reader status" sensor to `login_required`, checks the file again every minute,
and waits for you to run `login` again (no restart needed).

## Config

See `dist/eero-reader.toml.example`. Poll interval defaults to 60 s (minimum
30). Errors back off by doubling up to 30 minutes. Two requests per poll
(network, devices), plus the account list at start and every six hours.
