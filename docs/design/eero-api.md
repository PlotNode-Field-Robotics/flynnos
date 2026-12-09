# eero cloud API (unofficial), what `eero-reader` relies on

Decision F-050.4: FlynnOS reads Flynn's eero mesh with its own code
(`crates/eero-reader`) instead of the community Home Assistant integration
`schmittx/home-assistant-eero`, which is broken on current Home Assistant.

eero publishes no public API. Everything here was reverse-engineered by
community clients, so the shapes can change without notice. This note was
written from reading their source, not from calling eero: **no real eero
account was contacted while writing this or the code**. Every field is marked:

- **confirmed**: two or more independent clients read it the same way;
- **one source**: one client reads it, taken as likely;
- **uncertain**: guessed, seen only in passing, or the clients disagree. The
  reader parses these tolerantly (missing or odd values become "unknown", never
  an error).

## Sources

1. `343max/eero-client` (Python, the original small client): https://github.com/343max/eero-client (`eero/client.py`, `eero/eero.py`). Login, refresh, account, networks, devices, eeros, reboot.
2. `schmittx/home-assistant-eero` (HA custom integration, v1.8.1): https://github.com/schmittx/home-assistant-eero (`custom_components/eero/api/`). The richest field list: client `source`, `connectivity`, `usage`, network `health`, `speed`, `resources`, Plus gating.
3. `jrlucier/eero_tracker` (HA device tracker, same login code as source 1): https://github.com/jrlucier/eero_tracker
4. `arvarik/eero-go` (Go, typed structs, newest of the clients read): https://github.com/arvarik/eero-go (`eero/device.go`, `eero/network.go`, `eero/auth.go`) and https://pkg.go.dev/github.com/arvarik/eero-go/eero
5. `eero-api` Rust crate 0.1.0 (async client): https://docs.rs/crate/eero-api/0.1.0/source/README.md (endpoint list, Plus note on activity)
6. `eero-api` on PyPI (login flow, Amazon-login caveat): https://pypi.org/project/eero-api/2.1.0/
7. `yepher/eeroMonitor` (endpoint list incl. `/devices?thread=true`): https://github.com/yepher/eeroMonitor
8. `yeraze/eeroVista` (a poller; says eero rate-limits, suggests 30 to 60 s polling): https://yeraze.github.io/eeroVista/api-reference.html
9. eero help on connection strength (what the bars mean): https://support.eero.com/hc/en-us/articles/215072846

## Base URL and envelope

- Base URL `https://api-user.e2ro.com`, versioned paths `/2.2/...` (confirmed:
  sources 1, 2, 4). HA sends writes to `/2.3/...`; reads work on 2.2.
- Every reply is JSON `{"meta": {"code": 200, "server_time": "..."}, "data": ...}`
  (confirmed). Errors put the code and a string in `meta`
  (`meta.error`, for example `error.session.refresh`).
- Auth is a cookie named `s` holding the session token: `Cookie: s=<token>`
  (confirmed: sources 1, 2, 4, 7).
- Resource links inside replies are relative URLs such as `/2.2/networks/12345`
  and `/2.2/eeros/67890`; clients are told to follow them rather than build
  paths (source 4). The reader does the same.

## Login (two steps, then a long-lived session)

1. `POST /2.2/login` body `{"login": "<phone or email>"}`. eero sends a code by
   SMS or email. Reply `data.user_token` (confirmed). This token is not usable
   yet.
2. `POST /2.2/login/verify` with `Cookie: s=<user_token>` and body
   `{"code": "<code>"}`. After this the same `user_token` is the active session
   (confirmed). Source 2 uses a string code.
3. Refresh: `POST /2.2/login/refresh` with the cookie returns a new
   `data.user_token` (confirmed). The clients call it when a request returns
   HTTP 401 with `meta.error` of `error.session.refresh` (sources 1, 2) or
   `error.session.invalid` (source 2). If refresh also fails, a new login is
   needed.
4. Accounts that sign in with Amazon do not work with this flow (sources 1, 2,
   6). The workaround is a plain phone/email admin account on the network.
5. Session lifetime: not documented anywhere read. Clients store the token and
   reuse it for months (uncertain). `eero-reader` refreshes on 401 and writes
   the new token back to its session file.

## Endpoints used (all GET, read-only)

| Path | Gives | Status |
|---|---|---|
| `/2.2/account` | `data.networks.data[]` each with `url` (`/2.2/networks/<id>`) and `name` | confirmed |
| `/2.2/networks/<id>` | the network: `name`, `status`, `health`, `speed`, `eeros.data[]` (the nodes, embedded), `clients.count`, `resources{devices, eeros, ...}`, `premium_status`, `gateway_ip`, `ip_settings` | confirmed (embedded `eeros.data`: sources 2, 4) |
| `/2.2/networks/<id>/devices` | `data[]` of every client eero knows, connected or not | confirmed |
| `/2.2/networks/<id>/eeros` | the nodes again (source 1) | confirmed; used only as a fallback |

Other endpoints exist (profiles, guest network, insights, `/2.2/eeros/<id>`)
and are not used. The reader makes **two requests per poll** (network and
devices) plus one account call at start and every six hours.

Write calls exist in the clients (reboot, pause a device, LED, speed test,
guest network, DNS). `eero-reader` implements none of them; any future write
sits behind `allow_writes` (default false).

## Network: fields

| Field | Path in `data` | Status |
|---|---|---|
| name | `name` | confirmed |
| status | `status` (for example `connected`) | confirmed |
| WAN / internet | `health.internet.status`, `health.internet.isp_up` (bool) | confirmed (2, 4) |
| mesh health | `health.eero_network.status` | confirmed (2, 4) |
| clients count | `clients.count` | one source (2); falls back to counting `devices` |
| speed test, last result | `speed.date`, `speed.down.value` + `speed.down.units`, `speed.up.value` + `speed.up.units`, `speed.status` | confirmed (2, 4) |
| speed test latency | not seen in any client's `speed` object | uncertain; the reader reads `speed.latency` / `speed.latency_ms` if present and otherwise publishes nothing |
| public IP | `ip_settings.public_ip` | confirmed; not published |
| ISP | `geo_ip.isp` | confirmed; not published |
| Plus state | `premium_status`, `capabilities.premium.capable` | confirmed (2) |

The speed block is only the **last** result eero's own scheduled or manual
test stored. Triggering a test is a POST (write) and is not done.

## eero node ("eeros.data[]"): fields

| Field | Key | Status |
|---|---|---|
| id | last part of `url` (`/2.2/eeros/<id>`) | confirmed |
| location name | `location` (the room name Flynn set) | confirmed |
| model | `model` (for example `eero 6+`), `model_number` | confirmed |
| status | `status` (`green` is up in the clients that print it), `state` | confirmed (4); exact value set uncertain |
| gateway | `gateway` (bool, the node wired to the modem) | confirmed (2, 4) |
| also gateway | `is_primary_node`, `using_wan` | one source (4) |
| backhaul wired or not | `wired` (bool) and `connection_type` (`wired` / `wireless`) | one source (4); semantics from the field names |
| mesh quality | `mesh_quality_bars` (0 to 5) | one source (4); eero's own bar scale (9) |
| firmware | `os_version`, `os`, `update_available` (bool) | confirmed (2, 4) |
| clients on this node | `connected_clients_count` | confirmed (2, 4) |
| IP | `ip_address` | one source (4) |
| MAC | `mac_address`, `ethernet_addresses[]`, `wifi_bssids[]` | confirmed |
| serial | `serial` | confirmed; the reader never publishes it |
| heartbeat | `heartbeat_ok`, `last_heartbeat` | one source (4) |
| bands | `bands[]` | one source (4) |
| power | `power_info.power_source` | one source (4) |
| **which node this node hangs off** | **no field found** | **uncertain**: none of the clients read an upstream parent for a node. The reader draws wired nodes and wireless nodes to the gateway with `inferred: true`, and uses a `source` / `parent` object if eero ever sends one (same shape as a client's `source`) |

So a three-node mesh where one node is a "daisy chain" off another will be
drawn flat (every satellite to the gateway) until eero exposes the parent.

## Client ("devices[]"): fields

| Wanted | Key | Status |
|---|---|---|
| id | `url` (`/2.2/networks/<n>/devices/<mac-ish>`), `mac` | confirmed |
| MAC | `mac` | confirmed |
| nickname | `nickname` (set in the eero app, may be null) | confirmed |
| hostname | `hostname` | confirmed |
| display name | `display_name` | one source (4) |
| IP | `ip` (IPv4 string, null when offline), `ips[]`, `ipv4`, `ipv6_addresses[]` | confirmed (`ip`); others one source (4) |
| manufacturer | `manufacturer` | confirmed |
| device type | `device_type` (`laptop_computer`, `phone`, `light`, `generic`, ...) | confirmed (2 lists ~50 values) |
| connected | `connected` (bool) | confirmed |
| wired / wireless | `wireless` (bool) and `connection_type` (`wired`, `wireless`) | confirmed |
| **source node (which eero it is on)** | `source.location` (room name), `source.url` (`/2.2/eeros/<id>`), `source.serial_number`, `source.is_gateway`, `source.model`, `source.display_name` | **confirmed that `source.location` exists** (2, 4); `source.url` and `serial_number` one source (4). The reader matches on `source.url`, then `serial_number`, then `location` |
| band / frequency | `interface.frequency` + `interface.frequency_unit` (for example `5` `GHz`); `connectivity.frequency` (MHz integer, for example 5180) | `interface` confirmed (2, 4); `connectivity.frequency` one source (4) |
| channel | `channel` | confirmed |
| **signal** | `connectivity.signal` as text `"-52 dBm"` (HA splits it on space) | confirmed (2); also `connectivity.signal_avg`, `connectivity.score`, `connectivity.score_bars` (0 to 5) one source (4). Wired clients have no signal |
| link rates | `connectivity.rx_rate_info` / `tx_rate_info` (`rate_bps`, `mcs`, `nss`, `channel_width`, `phy_type`), `connectivity.rx_bitrate` | one source (4) / confirmed (2 reads `channel_width`) |
| last active | `last_active` (ISO 8601), `first_active` | confirmed |
| **usage (live)** | `usage` | **uncertain, the two clients disagree**: HA reads `usage.down_mbps` and `usage.up_mbps`; eero-go reads `usage.download`, `usage.upload`, `usage.units`. The reader accepts both and publishes Mbit/s. Only present while the client is moving data (assumption). |
| usage (totals per day/week/month) | insights endpoints under the network's `resources.insights` link (HA's `activity` code, source 2) | **needs eero Plus** (2, 5); not used |
| paused | `paused` (bool) | confirmed |
| profile | `profile.name`, `profile.url` | confirmed (2, 4) |
| guest | `is_guest` | confirmed |
| private MAC | `is_private` | confirmed |
| SSID | `ssid` | one source (4) |

## What needs eero Plus

Confirmed by sources 2 and 5, and the HA integration README ("activity data
(requires Eero Plus subscription)", "backup networks", "blocked apps"):

- activity / insights: per-day, week and month data usage per network, node
  and device; ad-block and threat counters; inspected-traffic counts;
- profile content blocking, ad blocking, DNS policies, backup access points.

Not Plus (everything `eero-reader` publishes): account, network, health,
last speed test, nodes, device list with source, signal and live usage.

## Rate limits and etiquette

No limit is documented. eeroVista (source 8) says eero rate-limits and
recommends polling every 30 to 60 s. `eero-reader` polls every 60 s by
default, refuses less than 30 s, makes two requests per poll, and backs off
exponentially (up to 30 min) on any error. A 429 or any 5xx counts as an
error.

## What we could not confirm without calling eero

Flynn's first `eero-reader once` run on ARCADE is the real test. Open points:

1. Whether `usage` is `{down_mbps, up_mbps}` or `{download, upload, units}` on Flynn's firmware (both parsed).
2. Whether a node's upstream parent is exposed anywhere (the topology marks node edges `inferred`).
3. Whether `speed` ever carries latency.
4. The exact `status` strings for nodes.
5. Session lifetime and whether `login/refresh` is needed in practice.
