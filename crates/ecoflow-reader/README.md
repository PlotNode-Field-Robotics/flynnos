# ecoflow-reader

Reads and controls an **EcoFlow DELTA Pro** (original, 3.6 kWh, with up to two
extra batteries) over the unit's local Wi-Fi TCP port 8055 and publishes it to
MQTT with Home Assistant discovery. No cloud, no account, no Bluetooth. Packaged
as the Home Assistant add-on `addons/ecoflow-reader`.

- Protocol table, every field and every control, with sources and what was
  confirmed on a real unit: [`docs/design/ecoflow-wifi.md`](../../docs/design/ecoflow-wifi.md)
- Reads always on. **Writes are off** unless `allow_writes` is true. Every write
  is range-checked, sent, read back from the unit's own next report, and logged.
- Port 8055 has no encryption and no login: anyone on your LAN can talk to the
  unit. Keep it off guest networks.
- Pure Rust, dependencies `rumqttc` (plain TCP, no TLS) and `serde_json`.

## Run it by hand (bench)

```sh
cargo build --release -p ecoflow-reader
ecoflow-reader --list-controls
ecoflow-reader --once --host ADDRESS                       # listen, print decoded state
ecoflow-reader --dump --host ADDRESS                       # plus raw payloads (contain serials!)
ecoflow-reader --write ac_out=OFF --host ADDRESS           # dry run: checks and shows the frame
ecoflow-reader --write ac_out=OFF --host ADDRESS --yes --allow-writes   # sends it, waits for the read-back
ecoflow-reader --write power_off=PRESS --host ADDRESS --yes --allow-writes  # switches the unit OFF
```

Writes go one at a time. Power off (2/32/41) is a button: it takes only `PRESS`
and is never confirmed: a closed link, a failed link and silence are all reported
as not confirmed, and a unit that reports again as still on. Factory reset is not in
the code.

The service (what the add-on runs) is `ecoflow-reader --config /data/options.json`
with the broker in `ECOFLOW_MQTT_HOST`, `_PORT`, `_USER`, `_PASSWORD`.

## Options

| option | default | meaning |
|---|---|---|
| `host` | required, no default | The unit's address on your network. |
| `port` | 8055 | TCP port. |
| `name` | EcoFlow DELTA Pro | Device name in Home Assistant; also makes the topic and entity ids. |
| `allow_writes` | false | Create the controls and accept commands. |
| `poll_interval_s` | 5 | How often state is published (the unit pushes faster; the latest is published). |
| `slow_interval_s` | 300 | How often the one read request (DC charging current) is repeated. |
| `stale_timeout_s` | 20 | No frames for this long: drop the connection and reconnect. |
| `write_timeout_s` | 10 | How long a write waits for the unit to report the new value. |
| `log_level` | info | `debug`, `info`, `warning`, `error`. |

## Layout

| file | what |
|---|---|
| `src/frame.rs`, `src/crc.rs` | framing, checksums, stream decoder that resynchronises |
| `src/layout.rs` | field layouts of the status frames, as data |
| `src/snapshot.rs` | latest decoded values and derived ones |
| `src/entities.rs` | every sensor and binary sensor and the state JSON |
| `src/controls.rs` | every control: ranges, frame, read-back |
| `src/discovery.rs` | Home Assistant discovery payloads and topics |
| `src/device.rs` | the session: publishing, writes and their confirmation, reconnect |
| `tests/fixtures/` | real frames with serial numbers and chip id replaced |

## Fake unit for tests

`cargo run -p ecoflow-reader --bin ecoflow-fake -- --listen 127.0.0.1:8055 --record writes.log`
replays the scrubbed fixture frames and applies and records control frames
(`src/fake.rs`). A unit test checks that every control's frame changes the fake
so that the reader's read-back holds. The test bench uses it for end-to-end runs.
