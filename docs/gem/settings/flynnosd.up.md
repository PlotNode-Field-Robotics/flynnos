---
id: flynnosd.up
kind: settings
summary: The [up] and [[target]] parts of the service settings: which machines and services FlynnOS checks, how often, and when a problem should reach you
spec_hash: 94b68459ab69b841
---

# flynnosd.up

The `[up]` part and the `[[target]]` blocks of the service settings (`flynnosd.toml`) decide what the "Up" checker watches. A target is a thing you want to know is alive: a machine, Home Assistant, a NAS. You touch this part to add or switch on a target, to say which ones matter, and to tune how fast a problem is noticed.

`[up]` holds the pace for every target. Each `[[target]]` block describes one target: where to connect, and whether it matters. FlynnOS ships example targets, all switched off: `arcade`, `ha-yellow`, `macbook-a`, `macbook-b`, `nuc`, `solar-pi` and `pikvm`. A `[[target]]` with the same `id` replaces the example, so `enabled = true` is enough to turn one on. A new `id` adds a new target.

A check is a plain TCP connection to the host and port. If the port answers, the target is reachable, and the time it took is the latency shown. A target tied to a device (see `device`) is also checked deeper: logged in, doing its job, and data fresh. The first level that fails decides what you see: Down, Key failed, Stale, Updating, Up or Off. A first failure is looked at a second time a few seconds later before it counts. The current states are in `get @health`.

A target marked `important` that stays bad for long enough puts a question in "waiting on Flynn". It closes by itself when the target is Up again. Where the service also reaches the device list (ARCADE), a silent target is compared with the ready devices: when exactly one lists the target's `host` among its `addresses` (letter case aside) and that device has been silent for five minutes too, the target is Off and raises nothing; the device's `always_on` mark ([device](../item-kind/device.md)) says whether it is Down. While the device is silent but not yet that long, the target shows Down and its question waits. No such device, more than one, a device that does answer, or no recent look: Down and the question, as for any target. A target's `important` and `down_alert_s` govern only its own question: an always-on device that is down is asked about either way, after its own five minutes. Key failed, Stale and a failed job check raise as before.

The checker only connects and reads. For each target it writes a short note on an asset: the first time a target answers, an unconfirmed asset is made for it, and each change of state is recorded as a `health` reading on that asset (at most one every 5 minutes per target, so a flapping device cannot flood it).

To change a setting safely, edit `flynnos.toml` (there these go under `[service.up]` and `[[service.target]]`), run `flynnos check`, then `flynnos apply`. Every setting here is read when the service starts, so a change needs a restart: `flynnos apply --restart` does it. A value that is not allowed is refused by the check, and the service will not start with it.

## Example

```toml
[up]
interval_s = 30
down_alert_s = 120

[[target]]
id = "nuc"
enabled = true

[[target]]
id = "nas"
name = "NAS"
host = "nas.example"
port = 445
important = true
```

## Settings

### up.interval_s
<!-- gem: config-key/flynnosd.up.interval_s | de3ae5c6906e9a53 -->

Value: 30..60 seconds between checks of a healthy target, default 30

How many seconds pass between checks of a target that is healthy. A whole number from 30 to 60. The default is `30`. A longer gap means a slower alarm. A shorter one is not allowed, so a flapping device cannot be hammered.

```toml
[up]
interval_s = 45
```

### up.backoff_max_s
<!-- gem: config-key/flynnosd.up.backoff_max_s | 4b27bc30f6d2f8ea -->

Value: 30..900, default 300: the longest gap while a target is down

The longest gap between checks while a target is down. The gap doubles from `interval_s` on each failure, up to this number of seconds. A whole number from 30 to 900, and never less than `interval_s`. The default is `300`. Backing off keeps a dead device from being poked every half minute. It returns to normal on the first good answer.

```toml
[up]
backoff_max_s = 600
```

### up.down_alert_s
<!-- gem: config-key/flynnosd.up.down_alert_s | e8a83e0c48e865f6 -->

Value: 30..86400, default 300: an important target bad this long goes to waiting on Flynn

How long an important target may stay Down, Key failed or Stale before it appears in "waiting on Flynn". A whole number from 30 to 86400 seconds. The default is `300`. A target can override it with its own `down_alert_s`. A target that stays "Updating" for more than 30 minutes is treated as bad too, so an update that never ends is not ignored.

```toml
[up]
down_alert_s = 120
```

### up.timeout_ms
<!-- gem: config-key/flynnosd.up.timeout_ms | 5549aa8223304512 -->

Value: 200..10000, default 2000: how long a connect may take

How long one connection attempt may take before the target counts as "timed out", in milliseconds. A whole number from 200 to 10000. The default is `2000`. Checks run one after another, so a long timeout on many dead targets makes a round slow.

```toml
[up]
timeout_ms = 1500
```

### target[].id
<!-- gem: config-key/flynnosd.target[].id | 85967d1125f35251 -->

Value: string, required: the target's id (lower-case words); the same id as a built-in example replaces it

The name of one target. It is required and unique. Lower-case letters, digits and `-`, starting with a letter, up to 32 long. It is what `get @health/<id>` is asked with. If it matches a shipped example, your block replaces that example, and anything you leave out keeps the example's host, port, name and `important` flag.

```toml
[[target]]
id = "ha-yellow"
enabled = true
```

### target[].name
<!-- gem: config-key/flynnosd.target[].name | 927f24d3dec9d604 -->

Value: short name shown in the Up list

The short label shown in the Up list, like `HA Yellow`. Up to 40 characters, with no control characters. Without it the target keeps the example's name, or else its `id`.

```toml
[[target]]
id = "nas"
name = "NAS"
host = "nas.example"
port = 445
```

### target[].host
<!-- gem: config-key/flynnosd.target[].host | 7a0b5dec35f94ad1 -->

Value: host name or address; default from its device or the example

The host name or address that is connected to. No leading `-`, no spaces and no `@`. If the target names a `device`, the host comes from that device's URL or ssh host. A shipped example has its own host. Otherwise it is required.

```toml
[[target]]
id = "nas"
host = "nas.example"
port = 445
```

### target[].port
<!-- gem: config-key/flynnosd.target[].port | 90023ae975f5b95c -->

Value: 1..65535; default from its device or the example

The TCP port that must answer for the target to count as reachable, from 1 to 65535. A port that answers is the proof. With a `device`, it defaults to the port in the device's URL (80 or 443 when none is written) or to its ssh port. A shipped example has its own port. Otherwise it is required.

```toml
[[target]]
id = "ha-yellow"
port = 8123
```

### target[].device
<!-- gem: config-key/flynnosd.target[].device | 936b7d097c625ce7 -->

Value: a [[device]] id whose plugin answers logged in, doing its job and fresh

The id of a `[[device]]` that goes with this target, so its plugin can answer the deeper checks: logged in, doing its job and data fresh. Without it only reachability is checked. A device that does not exist is refused.

```toml
[[target]]
id = "ha-yellow"
device = "ha"
```

### target[].enabled
<!-- gem: config-key/flynnosd.target[].enabled | 4cd92ba574180e66 -->

Value: bool, default true; false shows Off

Switches checking on or off. An off target shows as Off. The default is `true` for a `[[target]]` you write. The shipped examples are off until you write a block for them.

```toml
[[target]]
id = "nuc"
enabled = true
```

### target[].important
<!-- gem: config-key/flynnosd.target[].important | 0af7e0ba7d6a78f8 -->

Value: bool, default false: down for long goes to waiting on Flynn

Marks a target whose being down matters: after `down_alert_s` it puts a question in "waiting on Flynn". The default is `false`, except for the shipped examples `arcade` and `ha-yellow`, which are important. Important targets also sort first within a state.

```toml
[[target]]
id = "ha-yellow"
important = true
```

### target[].stale_after_s
<!-- gem: config-key/flynnosd.target[].stale_after_s | 917675604aba01e5 -->

Value: 30..604800: data older than this is Stale (plugin targets)

How old the last good reading may get before the target shows Stale, in seconds, from 30 to 604800. There is no default, so a target is never Stale unless you set this. Only a device whose plugin reports the age of its last good reading can be Stale. It is for a case like solar numbers that have not changed for 10 minutes.

```toml
[[target]]
id = "ha-yellow"
device = "ha"
stale_after_s = 600
```

### target[].down_alert_s
<!-- gem: config-key/flynnosd.target[].down_alert_s | 2e73b00fcad842b8 -->

Value: 30..86400: this target's own alert delay

This target's own delay before it is raised in "waiting on Flynn", instead of `[up]`'s `down_alert_s`. From 30 to 86400 seconds. It only matters for an important target.

```toml
[[target]]
id = "ha-yellow"
important = true
down_alert_s = 120
```

### target[].asset
<!-- gem: config-key/flynnosd.target[].asset | 15052537f69a021a -->

Value: asset id like AS-12 that gets last seen and the change record

Pins the target to an existing asset, by its id like `AS-12`, instead of the one FlynnOS makes for it. By default the first time a target answers, an unconfirmed asset is made, and each change of state is a `health` reading on it. With a pin, no asset is made. The pinned asset gets `last-seen` and `health` text readings instead, and the meters are added to it on first use. The "last seen" reading is written at most once a day; the current value is in `get @health`.

```toml
[[target]]
id = "nuc"
asset = "AS-12"
```

## See also

- [health](../registry/health.md): the lookup list that shows each target's state
- [Assets](../web-screen/assets.md): where the asset made for a target and its readings are
