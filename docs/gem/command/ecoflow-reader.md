---
id: ecoflow-reader
kind: command
summary: Reads an EcoFlow DELTA Pro over your own network and shows it in Home Assistant; controls are off by default
spec_hash: d975dd9405b5f8bb
---

# ecoflow-reader

`ecoflow-reader` talks to an EcoFlow DELTA Pro over your home network, with no cloud and no account, and publishes its readings to Home Assistant. It usually runs as the Home Assistant app "EcoFlow Reader".

It can also control the unit, but only when writes are allowed, which they are not by default. Every write is checked against its range, sent, and then confirmed from the unit's own next report. Ask Flynn before changing any setting. The unit's port has no password, so anyone on your network can reach it: keep it off guest networks.

## Commands

### ecoflow-reader

Runs the service with the options file named by `--config`.

Changes: it publishes readings. It sends controls only if writes are allowed.

```
ecoflow-reader --config /data/options.json
```

### ecoflow-reader --once

Listens to the unit named by `--host`, prints what it says and exits. `--port` changes the port (8055 if not given). `--dump` also prints the raw messages, which contain serial numbers, so do not paste them anywhere public.

Changes: nothing, it only reads.

```
ecoflow-reader --once --host ADDRESS
ecoflow-reader --dump --host ADDRESS
```

### ecoflow-reader --list-controls

Prints every control, its range and the key to use with `--write`.

Changes: nothing, it only prints.

```
ecoflow-reader --list-controls
```

### ecoflow-reader --write

Changes one control, given as `KEY=VALUE`. Without `--yes` it only checks and shows what would be sent. Sending also needs writes allowed, by `--allow-writes` or in the options. The `power_off` control switches the whole unit off and the unit never confirms it.

Changes: with `--yes` and writes allowed, one setting of the unit.

```
ecoflow-reader --write ac_out=OFF --host ADDRESS
```

`ecoflow-reader --help` prints the usage and `ecoflow-reader --version` the version.

## See also

- [eg4-reader](../command/eg4-reader.md): the reader for the inverters
- [home_assistant](../mcp-tool/home_assistant.md): look at what these readers publish
