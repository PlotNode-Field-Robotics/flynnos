---
id: flynnosd.ha_read
kind: settings
summary: The [ha_read] part of the service settings: let the Portal read a short list of Home Assistant values, and turn run-time counters into maintenance readings
spec_hash: 1191b58ad414d16d
---

# flynnosd.ha_read

The `[ha_read]` part of the service settings (`flynnosd.toml`) lets FlynnOS read a short list of values from Home Assistant. You touch it for two reasons: to fill the Home tiles in the Portal (a battery percentage, solar power), and to write the hours of a Home Assistant run-time counter onto an asset's maintenance meter, so nobody has to type them.

It only reads. The one connection sends the login, a subscription to the entities you list, and a keep-alive, and nothing else. It is off by default, and while it is off (or while no entity is listed) nothing connects anywhere and the tiles show nothing.

Only the entities you write in this part ever cross from Home Assistant: the ones on the tiles and the counters of the meters. Everything else is dropped. Home Assistant knows about doors, locks and cameras, so keep the list short and on purpose.

The connection is plain `ws://`, so use Home Assistant on your own network. Use a dedicated non-admin Home Assistant user for the token, so a fault in FlynnOS cannot hand over Home Assistant admin.

To change a setting safely, edit `flynnos.toml` (there these keys go under `[service.ha_read]`, and the lists under `[[service.ha_read.tile]]` and `[[service.ha_read.meter]]`), run `flynnos check`, then `flynnos apply`. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check, and the service will not start with it. If the reader cannot start (for example the token file has the wrong owner), the service keeps running and logs `home assistant read off` with the reason.

## Example

```toml
[ha_read]
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/flynnos/ha-read-token"

[[ha_read.tile]]
id = "power"
label = "Power"
entities = ["sensor.battery_percent"]

[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
unit = "h"
```

## Settings

### ha_read.enabled
<!-- gem: config-key/flynnosd.ha_read.enabled | 26649cedfcc7decf -->

Value: true or false, default false; read allowlisted Home Assistant entities for the Portal tiles (read-only)

Turns the Home Assistant read path on. The default is `false`. When `true`, `host`, `port` and `token_file` must all be set. It also needs at least one entity, on a tile or on a meter, or nothing connects. The meters use this same connection, so they are off when this is off.

```toml
[ha_read]
enabled = true
host = "ha.example"
port = 80
token_file = "/etc/flynnos/ha-read-token"
```

### ha_read.host
<!-- gem: config-key/flynnosd.ha_read.host | 2de190406aac54d7 -->

Value: string, required when enabled; Home Assistant's host name or address (plain ws, LAN only)

The name or address of Home Assistant on your network. Letters, digits and `. - _ :` only. There is no default: it is required when `enabled` is `true`. The connection is plain `ws://`, so do not use a name that leads across the internet. Only private, loopback and link-local addresses are connected to: a tailnet address (100.64.0.0/10) or a public one is refused.

```toml
[ha_read]
host = "ha.example"
```

### ha_read.port
<!-- gem: config-key/flynnosd.ha_read.port | 134291962ad4da40 -->

Value: integer 1 to 65535, required when enabled, no default; the port Home Assistant serves on (80 on the Yellow, 8123 elsewhere)

The port the meter and tile reader asks Home Assistant on, to read the states you listed. Whole number 1 to 65535, required when `enabled` is `true`, and no default on purpose (a Yellow serves on 80, other installs on 8123).

```toml
[ha_read]
port = 8123
```

### ha_read.token_file
<!-- gem: config-key/flynnosd.ha_read.token_file | 778767301e05d81d -->

Value: absolute path, required when enabled; a file holding only a long-lived token of a non-admin Home Assistant user, not readable by group or others

The absolute path of a file that holds a Home Assistant token and nothing else. There is no default: it is required when `enabled` is `true`. The token itself is never written in the settings.

Make a dedicated non-admin Home Assistant user, create a long-lived token for it, and put the token in that file on the machine that runs FlynnOS. Make the file belong to the user the service runs as and closed to everyone else (`chown flynnos`, `chmod 600`). The reader will not start if the file belongs to another user, if group or others have any rights on it, if it is not a plain file (a link is refused too), if it is empty or longer than 4096 bytes, if it is not text, or if it holds spaces or more than one line. The token is read once when the service starts, sent only in the login message to Home Assistant, and never logged or shown by any command.

```toml
[ha_read]
token_file = "/etc/flynnos/ha-read-token"
```

### ha_read.tile[].id
<!-- gem: config-key/flynnosd.ha_read.tile[].id | ff7287a429f5cdc9 -->

Value: string, required: the tile's short id (a-z, 0-9, _ and -, up to 32); unique

The short name of one tile in a `[[ha_read.tile]]` block. The Portal uses it to tell tiles apart. It is required: 1 to 32 of the letters a to z, digits, `_` and `-`. Each id may be used once. At most 16 tiles. A new tile is a settings edit, not new code.

```toml
[[ha_read.tile]]
id = "power"
entities = ["sensor.battery_percent"]
```

### ha_read.tile[].label
<!-- gem: config-key/flynnosd.ha_read.tile[].label | 0739c1c91637d96c -->

Value: string, default the id; the tile's title (up to 40 characters)

The title the Portal shows on a tile. It defaults to the tile's `id`. Up to 40 characters, with no control characters.

```toml
[[ha_read.tile]]
id = "power"
label = "Power"
entities = ["sensor.battery_percent"]
```

### ha_read.tile[].entities
<!-- gem: config-key/flynnosd.ha_read.tile[].entities | 71b374e2968fdd85 -->

Value: list of Home Assistant entity ids (like sensor.battery_percent), each a string or { id, label }; the allowlist, at most 8 per tile and 64 in all; none listed = the tile shows nothing

The list of Home Assistant entities one tile may show. Only these cross from Home Assistant, and a tile with none listed shows nothing. Each entry is a plain entity id (like `sensor.battery_percent`: lower case, one dot) or `{ id, label }` with the name to show. At most 8 per tile, and 64 in all across tiles and meters together. An entity may not repeat within one tile.

Only the state, the unit and the time it changed are kept, as outside data. A tile without a fresh value shows stale or unknown, never a made-up number.

```toml
[[ha_read.tile]]
id = "power"
entities = [
  "sensor.battery_percent",
  { id = "sensor.solar_power", label = "Solar" },
]
```

### ha_read.meter[].entity
<!-- gem: config-key/flynnosd.ha_read.meter[].entity | ca8c0fdb4542d811 -->

Value: Home Assistant entity id (like sensor.pump_runtime), required: the counter to read; added to the allowlist; one entity feeds one meter

The Home Assistant counter that feeds one maintenance meter: a run-time or odometer sensor whose number only goes up. It is required, written as an entity id like `sensor.example_runtime` (lower case, one dot, up to 200 characters). FlynnOS reads its value from time to time and writes it as a new reading on the meter, so the hours are in the ledger without anyone typing them. The entity is also added to the allowlist. One entity feeds one meter; listing it twice is refused.

A value lower than the last reading is never recorded, because a restarted counter is a person's decision (record it on the meter with `reset: true`). FlynnOS says so once in the log and waits until the number is above the last reading again. `unavailable`, `unknown` and a value that is not fresh are skipped without a word. A value that is not a number, is negative or is far too large is skipped with one log line. No log line carries a value. Each reading is written by the `ha` connector as an outside reading with the entity id as its source, so a person's own reading is never replaced.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
```

### ha_read.meter[].asset
<!-- gem: config-key/flynnosd.ha_read.meter[].asset | 5d10d01bec68f654 -->

Value: asset id like AS-1, required: the asset that owns the meter (it must exist when a reading is written)

The asset that owns the meter, by its id, like `AS-1`. It is required, and it is a thing already in your Assets list, such as a pump or a mower. FlynnOS never creates an asset. If it is not there when a reading is written (or was deleted), the meter writes nothing, logs one line and tries again after 6 hours, so adding the asset later needs no restart.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
```

### ha_read.meter[].meter
<!-- gem: config-key/flynnosd.ha_read.meter[].meter | 291bd8bca8963b00 -->

Value: string, required: the asset's meter name (a-z, 0-9 and -, up to 40), like runtime; the meter must already exist on the asset

The name of the meter on that asset that the readings go to, like `runtime`. It is required: the letters a to z, digits and `-`, up to 40, the same name you gave the meter when you added it to the asset. The meter must already exist as a counter (hours, miles, starts). FlynnOS never adds one. A name the asset does not have gives one log line and a retry after 6 hours.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
```

### ha_read.meter[].unit
<!-- gem: config-key/flynnosd.ha_read.meter[].unit | 2e75d718a6fde523 -->

Value: string, optional (up to 16 characters): the unit the readings are written in; must match the meter's unit, else the write is refused and the meter is parked

The unit the number is written in, like `h` for hours. It is a check, not a conversion. Leave it out and the reading takes the meter's own unit. If you set it, it must match the meter's unit exactly: if not, the ledger refuses the reading, one warning goes to the log, and the meter rests for 6 hours before it tries again. Text of 1 to 16 characters. To change units, such as seconds to hours, use `scale`.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
unit = "h"
```

### ha_read.meter[].step
<!-- gem: config-key/flynnosd.ha_read.meter[].step | bc6e757d833e0ca4 -->

Value: number above 0, default 1: the smallest rise over the last reading worth recording (in the meter's unit)

How much the counter must rise past the last reading before a new reading is worth writing. A number above 0 (from 1e-9 to 1e9). The default is `1`. It is in the meter's unit, after `scale`. A smaller rise writes nothing, and the next sample is compared again, so a small rise adds up until it is big enough. It keeps the ledger from filling with tiny changes.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
step = 5
```

### ha_read.meter[].every_min
<!-- gem: config-key/flynnosd.ha_read.meter[].every_min | 3b95ec37984801c0 -->

Value: integer 15 to 10080, default 60: at most one reading per this many minutes

At most how often, in minutes, this meter writes a new reading. A whole number from 15 to 10080 (a week). The default is `60`. It counts from the last reading in the ledger, including one from before a restart, so a restart does not bring an early reading. After a start, the first value only begins the watching and writes nothing, unless the meter has no reading at all yet (then it becomes the first reading). Later values are written once `every_min` has passed and the counter is at least `step` above the last reading.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
every_min = 360
```

### ha_read.meter[].scale
<!-- gem: config-key/flynnosd.ha_read.meter[].scale | 6287d8bda8d05c90 -->

Value: decimal number above 0, default 1: Home Assistant's value times scale is the value in the meter's unit (seconds to hours: 0.000277778)

The number Home Assistant's value is multiplied by to get the meter's unit. It is how a counter in seconds becomes hours. A number above 0 (from 1e-9 to 1e9). The default is `1`, which uses the value as it is. The result is kept to 6 decimals, and a result above 1e9 is taken as a wrong `scale` and not recorded. `step` and `every_min` work after this multiplication.

```toml
[[ha_read.meter]]
entity = "sensor.example_runtime"
asset = "AS-1"
meter = "runtime"
unit = "h"
scale = 0.000277778
```

## See also

- [Home](../web-screen/home.md): where the tiles show
- [Assets](../web-screen/assets.md): where the asset and its meters are kept
- [ha_registry](../settings/flynnosd.ha_registry.md): reads Home Assistant's device and area lists, with its own token
