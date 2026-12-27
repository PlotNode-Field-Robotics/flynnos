# EG4 Reader (Home Assistant add-on)

Reads one or more **EG4 3000EHV-48** inverters over their RS-232 port (Modbus
RTU) and publishes them to Home Assistant through MQTT discovery. One Home
Assistant device per inverter. It works with one inverter or many, one serial
cable each. No cloud, no extra hardware beyond a USB-to-RS-232 cable per
inverter.

Reading is always on and cannot change anything. **Writing settings is off by
default** and has two separate switches (see [Write gating](#write-gating)).

## Install

1. Install the **Mosquitto broker** add-on (or any MQTT broker Home Assistant
   knows as its MQTT service) and add the MQTT integration.
2. Settings, Add-ons, Add-on store, three-dot menu, Repositories: add
   `https://github.com/PlotNode-Field-Robotics/flynnos`.
3. Install **EG4 Reader**. Home Assistant pulls a prebuilt image from
   `ghcr.io/plotnode-field-robotics` (built on GitHub, see [`../README.md`](../README.md)),
   so nothing is compiled on your machine.
4. Plug in the cables, fill in the options (below), start the add-on.

Supported hardware architectures: aarch64 (Raspberry Pi, Home Assistant Yellow)
and amd64.

## Cable and wiring

- Each inverter has an RS-232 communication port. Use a **USB-to-RS-232
  adapter cable** (an FTDI chip such as the FT231X is known to work) between that
  port and a USB port on the Home Assistant machine. Check the inverter manual
  for the connector and pinout; do not plug into the battery CAN or RS-485
  ports.
- Serial settings are fixed: **9600 baud, 8 data bits, no parity, 1 stop bit**,
  Modbus RTU, slave id 1 (the inverter default).
- Use the stable path under `/dev/serial/by-id/` as the port, not
  `/dev/ttyUSB0`: `ttyUSBn` numbers can swap between reboots, and with two
  inverters you would read the wrong one. Find the path in Settings, System,
  Hardware, All hardware (look for your adapter), or run `ls
  /dev/serial/by-id/` in the Terminal add-on with advanced mode on. Two
  identical adapters need different serial strings in their by-id names; most
  FTDI cables have unique ones.

## Options

```yaml
devices:
  - name: Inverter 1
    port: /dev/serial/by-id/usb-FTDI_...-if00-port0
  - name: Inverter 2
    port: /dev/serial/by-id/usb-FTDI_...-if00-port0
poll_interval_s: 5
slow_interval_s: 600
allow_writes: false
allow_power_control: false
log_level: info
```

| option | default | meaning |
|---|---|---|
| `devices[].name` | required | Shown in Home Assistant as the device name. Must differ between devices. |
| `devices[].port` | required | Serial port, preferably a `/dev/serial/by-id/...` path. |
| `devices[].slave` | 1 | Modbus slave id, 1 to 247. |
| `poll_interval_s` | 5 | How often live values are read. |
| `slow_interval_s` | 600 | How often settings and the serial number are re-read. |
| `allow_writes` | false | Create setting controls and accept commands. See below. |
| `allow_power_control` | false | Also allow the remote on/off switch. Needs `allow_writes`. |
| `log_level` | info | `debug`, `info`, `warning` or `error`. |

The MQTT broker and its login come from Home Assistant itself (the add-on
declares `services: mqtt:need`); there is nothing to enter.

## Entities

Per inverter (a Home Assistant device named after `name`):

- **Live sensors**, each with a unit, device class and state class (so they work
  in the Energy dashboard and statistics): battery voltage, current and power;
  PV voltage, current and power; PV charging power; output voltage, current,
  frequency, active and apparent power; load percent; DC-DC and inverter
  temperature; mains voltage, frequency and power. Some rarely useful ones
  (inverter side values) are created disabled.
- **Working mode** (Power On, Standby, Mains, Off-Grid, Bypass, Charging,
  Fault), **Fault** and **Warning** (the names of the active flag bits, or
  `OK` when none is set; before 0.1.9 that showed as unknown), and a
  **Fault active** problem sensor.
- **Up** (connectivity) and **Health** (`up`, `degraded`, `down`): up means a
  good read within three polls (at least 15 s) and fewer than three failed polls
  since, degraded means the last good read was under 5 minutes ago, down means
  longer or never. A read cycle of 10 seconds or more is logged and noted in the
  `note` attribute of Health; it does not change the level. The other entities are available only while it is up: when
  reads fail or the port will not open, old values are not shown as live. With
  the default options that takes about 20 seconds. Up and Health stay available.
- **Settings**, as diagnostic sensors while writes are off, or as controls when
  they are on (below).

Battery percent (register 229) is not published: it reads 0 unless a BMS is
linked to the inverter.

The inverter serial number is read and used locally as the Home Assistant
unique id, so entities survive swapping cables or ports. New entities appear only
once it has been read; a failed read never changes the id. An inverter that
answers that it has no serial number gets its `name` as the id. It is not logged and
not shown unless you use `--show-serial` on the command line.

## Write gating

Two switches, both **off** by default:

1. `allow_writes: true` creates controls for every R/W setting in the register
   map and accepts commands for them: select (enumerations), number (with min,
   max, step and unit), and a button for "exit fault mode". With it off, no
   command topic is subscribed and the program refuses to build a write frame.
2. `allow_power_control: true` (needs `allow_writes`) adds the **remote
   switch** (register 420: remote shutdown / turn-on). Shutdown **cuts power
   to everything the inverter feeds**, so it has its own switch.

Every write, from a control, the command line or an MQTT message:

- is checked against the register's allowed values first (enum members only;
  numbers in range and on the step), and against the manual's rules between
  settings (bulk >= float, back-to-battery above back-to-utility, cut-off below
  back-to-utility; the related register is read from the inverter first), and
  refused with a log line otherwise;
- is refused with a log line, never kept for later, when it comes from Home
  Assistant while the serial port is closed, or has waited more than 5 seconds
  behind a failing line (checked again just before every send, retries
  included; time the host spent suspended counts), or was read from
  the broker before a reconnect: press the control again once the inverter is
  back;
- if no good reply comes to a write that was sent (every try lost, too old to
  send again, or an error reply other than a plain refusal, Modbus exception
  1, 2 or 3, of the only try), logs that the result is unknown and reads the
  value back without sending the write again;
- reads the old value, writes it (Modbus function 06), reads it back and
  compares; a mismatch or an unreadable read-back is logged as an error;
- is logged in the add-on log with register, old value, new value and source
  (`mqtt` or `cli`).

Warning flags (108 and 109) are marked R/W in the register map, but they are
status flags the inverter sets itself, so they are never writable here. Their
word order (108 high, 109 low) was verified on hardware on 2026-12-07.

**Where the limits come from.** Ranges and option lists follow the setting
programs of the EG4 3000EHV-48 user manual (output voltage 110/115/120 V,
charging current 10.0 to 80.0 A, mains charging current 2.0 to 80.0 A (both
in 0.1 A, because real units hold values off the 10 A steps), bulk and
float from 48 V, back-to-utility 44.0 to 57.2 V, cut-off 40.0 to 54.0 V,
equalization 48 to 64 V and 5 to 900 min in 5 min steps). Bulk is capped at
60.0 V, below the manual's 62.0 V. Battery overvoltage protection (323) has no
manual program; its assumed range is 48.0 to 66.0 V (66.0 V was read from a real
unit) and it must stay above bulk. Limits apply to writes only: a value read
from the inverter always shows, even outside them (an unlisted option shows as
`unknown (n)`), and never blocks writing a known value.
Check the values against your battery specification before enabling writes. A
wrong charge voltage can damage a battery. You use writes at your own risk.

## Command line (bench testing)

The binary also works without Home Assistant, for example on a laptop with the
cable attached:

Only one `eg4-reader` can hold a serial port at a time: while the service is
running, these commands answer "port in use" for its ports.

```sh
eg4-reader --once --port /dev/ttyUSB0           # read once, print decoded values
eg4-reader --dump --port /dev/ttyUSB0           # plus every raw register
eg4-reader --once --config options.json         # every device in a config file
eg4-reader --write 335=600 --port /dev/ttyUSB0 --allow-writes          # preview
eg4-reader --write 335=600 --port /dev/ttyUSB0 --allow-writes --yes    # send
```

`--write` without `--yes` only validates and shows the current value. Register
420 additionally needs `--allow-power-control`. `--help` lists everything. A
config file may be JSON (Home Assistant's `options.json`) or TOML; the MQTT
broker is read from `mqtt.host` and friends or from `EG4_MQTT_HOST`,
`EG4_MQTT_PORT`, `EG4_MQTT_USER` and `EG4_MQTT_PASSWORD`.

## Troubleshooting

- **Up is off / "no live data" in the log**: check the cable and the by-id path,
  and that nothing else (another add-on, Solar Assistant, a monitoring dongle)
  has the same port open. Only one program can talk to an inverter at a time.
- **Add-on will not start, "No MQTT broker found"**: install and start
  Mosquitto, and add the MQTT integration.
- **Port does not exist**: the add-on retries every 10 seconds and logs a
  warning; the by-id name only appears while the cable is plugged in.
- **Settings shown as `unknown`**: the settings block could not be read twice in a
  row, so the old values are no longer shown. It is retried every
  `slow_interval_s`, and right after an outage ends. They are read in the same poll
  that ends the outage, and show as unknown only if that read fails.
- **No new entities, "the serial number could not be read yet" in the log**: the
  inverter answers other reads but not that one. Entities Home Assistant already
  has keep working; check the cable. On a new install a single "status"
  diagnostic sensor says why until the number is read (it is read again on every
  poll).

## Releasing

Bump `version` in `config.yaml` and merge to main. The `addon-images` workflow
builds this app from that commit and pushes
`ghcr.io/plotnode-field-robotics/{aarch64,amd64}-addon-eg4-reader:<version>`;
Home Assistant then offers the update. Details in [`../README.md`](../README.md).

## Credits and license

Register map and enumerations are from HotNoob's PythonProtocolGateway
(Apache-2.0); see `NOTICE` and `crates/eg4-reader/LICENSE-HotNoob-Apache-2.0`.
This project is MIT OR Apache-2.0. EG4 is a trademark of its owner; this is an
independent project.
