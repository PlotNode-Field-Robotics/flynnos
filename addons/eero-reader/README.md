# eero Reader (Home Assistant add-on)

Reads Flynn's eero mesh (read-only) from eero's cloud and publishes it to Home
Assistant through MQTT discovery: one device per eero node, a Network device
(WAN, last speed test, clients), one device_tracker per client, and the retained
topic `flynnos/network/topology` with the whole graph. Everything it publishes
is described in the [crate README](../../crates/eero-reader/README.md) and
the API notes in [`docs/design/eero-api.md`](../../docs/design/eero-api.md).

It cannot pause a device, reboot a node or change anything on the network.

## Install

1. Install the **Mosquitto broker** add-on and the MQTT integration.
2. Settings, Add-ons, Add-on store, three-dot menu, Repositories: add
   `https://github.com/PlotNode-Field-Robotics/flynnos` (skip if the EG4 Reader
   is already installed from it).
3. Install **eero Reader**. Home Assistant pulls a prebuilt image from
   `ghcr.io/plotnode-field-robotics` (built on GitHub, see [`../README.md`](../README.md)),
   so nothing is compiled on the Home Assistant machine.

## Log in (once)

The add-on cannot ask questions, so it logs in through two options. Use the
phone number or email of an eero **admin** (accounts that sign in with Amazon do
not work).

1. Open the add-on, Configuration. Set **login_identity** to the phone number
   with country code (`+15555550123`) or the email. Save.
2. Start (or restart) the add-on. eero sends a code by SMS or email. The log
   says "eero is sending a code".
3. Set **login_code** to that code. Save. Restart the add-on.
4. The log says "eero login complete". The add-on then clears `login_code` and
   `login_identity` itself. If the log says it could not, clear both by hand.
5. The session token is stored only in the add-on's private `/data` (mode 0600)
   and is never printed. It is not in the options, so it is not in HA backups'
   readable settings, and it is not on any other machine.

If a code is wrong or expires, set `login_identity` again and restart to get a
new one. If eero ever ends the session, the "Reader status" sensor shows
`login_required`; run the same steps again.

Restarting with `login_identity` still set does not send a second code while one
is pending.

## Options

| Option | Meaning |
|---|---|
| `poll_interval_s` | How often to ask eero's cloud, 30 to 3600 (default 60). Errors back off up to 30 minutes. |
| `track_clients` | `all` gives every client a device_tracker; `named` only those in `client_names`. (The topology topic always has every connected client.) |
| `client_names` | For `named`: nicknames, hostnames or MAC addresses. |
| `log_level` | debug, info, warning, error. |

## Using the same data on ARCADE

Anything that can reach the broker can subscribe to `flynnos/network/topology`
(retained JSON: nodes, clients, edges). ARCADE does not need the eero session.
If you would rather run the reader on ARCADE instead of in this add-on, use the
systemd unit in `crates/eero-reader/dist/`; run only one of the two.

## Releasing

Bump `version` in `config.yaml` and merge to main. The `addon-images` workflow
builds this app from that commit and pushes
`ghcr.io/plotnode-field-robotics/{aarch64,amd64}-addon-eero-reader:<version>`;
Home Assistant then offers the update. Details in [`../README.md`](../README.md).
