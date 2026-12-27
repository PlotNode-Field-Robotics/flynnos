# FlynnOS EcoFlow (Home Assistant add-on)

Reads and controls an **EcoFlow DELTA Pro** (and its extra batteries) over the
unit's local Wi-Fi port and publishes it to Home Assistant through MQTT
discovery. No cloud and no account. One Home Assistant device for the DELTA Pro
and one per extra battery.

Reading is always on. **Writing is off by default** (`allow_writes`).

Full details: [crate README](../../crates/ecoflow-reader/README.md) and the
[protocol and control table](../../docs/design/ecoflow-wifi.md).

## Install

1. Install the **Mosquitto broker** add-on (or any MQTT broker Home Assistant
   knows as its MQTT service) and add the MQTT integration.
2. Settings, Add-ons, Add-on store, three-dot menu, Repositories: add
   `https://github.com/PlotNode-Field-Robotics/flynnos`.
3. Install **FlynnOS EcoFlow**. Home Assistant pulls a prebuilt image from
   `ghcr.io/plotnode-field-robotics` (built on GitHub, see [`../README.md`](../README.md)),
   so nothing is compiled on the Home Assistant machine.
4. Set `host` to the unit's address (give the unit a fixed address in your
   router), then start the add-on.

Supported hardware architectures: aarch64 and amd64.

## Options

```yaml
host: 192.0.2.10        # required: your unit's address
port: 8055
name: EcoFlow DELTA Pro
allow_writes: false
poll_interval_s: 5
slow_interval_s: 300
stale_timeout_s: 20
write_timeout_s: 10
log_level: info
```

`host` has no default: the add-on will not start until you set it. Port 8055 on
the unit has no encryption and no login, so anyone on the same network can send
it commands. The MQTT broker and its login come from Home Assistant itself.

## What you get

- Sensors: battery level, input and output power, AC in/out (volts, amps, hertz,
  watts), solar/DC input, 12 V car and Anderson outputs, every USB port, all
  temperatures, remaining times, lifetime energy counters (usable in the Energy
  dashboard), versions and error codes (the rarely useful ones start disabled).
- Per battery pack (main and each extra): level, voltage, current, power,
  temperatures, cycles, health, capacities, cell voltage spread, and each cell.
- Binary sensors: Charging, Problem, AC input present, DC input active, Wi-Fi link.
- With `allow_writes` on: AC output, X-Boost, AC frequency, AC charging on/off
  and speed, 12 V car output, DC charging current and mode, beeper, screen
  brightness and timeout, unit and AC standby timeouts, AC always on and its
  minimum level, backup reserve and its level, charge limit, discharge limit,
  generator start and stop levels, and a **Power off** button.

## Writes

Each change is range-checked, sent, then confirmed by the unit's own next
report. The result is in the log and in the **Last write** sensor. If the unit
does not report the new value in `write_timeout_s`, the log says `MISMATCH`.
One write at a time: a change sent while the previous one is still waiting
for the unit is refused. A change that waited more than 5 seconds, arrived
while the unit or the broker was not connected yet, or is a retained or
redelivered MQTT message is never sent: the log and **Last write** say why.
Time the host spent suspended counts. A command the unit has not received when
the link is given up is thrown away, and a connection that takes nothing for 5
seconds is given up. This cannot recall a frame already on the air or already
inside the unit, so a change can still arrive a few seconds late.
So is any change while one of the unit's parts
has not reported for 15 seconds. **AC output off cuts power to whatever is plugged
into the AC sockets. Power off switches the whole unit off** (every output);
it is never shown as confirmed, because a unit that is off cannot say so, and a
closed link, a Wi-Fi fault and a silent unit look the same from here. Afterwards
the device is normally `unavailable` and the log says the outcome is not known:
**that is not proof that the unit is off, check the unit.** If it reports again,
**Last write** says `NOT confirmed, the unit is on`: it did not switch off, or
somebody switched it on again. The command is never sent again by itself, and if
the add-on restarts meanwhile it forgets the command (**Last write** says `none
yet`). You switch the unit back on by hand. Factory reset is deliberately not offered.

## When one part stops reporting

The inverter, the DC input, the battery manager and each battery report on their
own. If one is not heard for 15 seconds its values become unknown while the rest
stays live, and an extra battery that is gone no longer counts in Battery power
or Problem.

## When the Wi-Fi drops

The device goes `unavailable` (the add-on reconnects with backoff). The
**Wi-Fi link** binary sensor stays available and shows off, so an automation can
fall back to another integration.

## Releasing

Bump `version` in `config.yaml` and merge to main. The `addon-images` workflow
builds this app from that commit and pushes
`ghcr.io/plotnode-field-robotics/{aarch64,amd64}-addon-ecoflow-reader:<version>`;
Home Assistant then offers the update. After the first publish, make both
packages public once (see [`../README.md`](../README.md)).

## Testing without a unit

`ecoflow-fake` (same crate) is a fake DELTA Pro for the Home Assistant test
bench: `ecoflow-fake --listen 0.0.0.0:8055 --record writes.log` replays
synthetic frames, applies control frames to its pushed state (like the real
unit) and records them. Point `host` at it.
