---
id: eg4-reader
kind: command
summary: Reads EG4 3000EHV-48 inverters over a serial cable and shows them in Home Assistant
spec_hash: c0f4baa85996792c
---

# eg4-reader

`eg4-reader` reads EG4 3000EHV-48 inverters over their serial (RS-232) port and publishes what they say to Home Assistant, one device for each inverter. No cloud is used. It usually runs as the Home Assistant app "EG4 Reader", which starts it for you with the options you set there.

It can also change inverter settings, but that is off unless you turn it on, and the remote power switch has a second lock because turning an inverter off cuts power to what it feeds. Ask Flynn before changing any inverter setting. A wrong charge voltage can damage a battery. Only one program can use a serial port at a time, so the commands below say the port is in use while the app is running.

## Commands

### eg4-reader

Runs the service, with `--config` naming the options file (`/data/options.json` when that exists).

Changes: it publishes readings. It writes inverter settings only if writes are allowed and Home Assistant sends one.

```
eg4-reader --config options.json
```

### eg4-reader --once

Reads each inverter once, prints the values and exits. `--port` names a serial port for a bench test without a config file, and `--slave` the Modbus id (1 if not given). `--dump` also prints every raw register. The serial number is hidden unless you add `--show-serial`.

Changes: nothing, it only reads.

```
eg4-reader --once --port /dev/ttyUSB0
eg4-reader --dump --config options.json
```

### eg4-reader --write

Changes one setting, given as `REG=VALUE`. Without `--yes` it only checks the value and shows the current one. Writing also needs `--allow-writes` or the same switch in the config, and register 420, the power switch, needs `--allow-power-control` as well. With several inverters, `--device` names one.

Changes: with `--yes`, one inverter setting. It reads the value back and says if it does not match.

```
eg4-reader --write 335=600 --port /dev/ttyUSB0 --allow-writes
```

`eg4-reader --help` lists everything and `eg4-reader --version` prints the version.

## See also

- [sok-reader](../command/sok-reader.md): the reader for the SOK battery
- [ecoflow-reader](../command/ecoflow-reader.md): the reader for the EcoFlow
- [home_assistant](../mcp-tool/home_assistant.md): look at what these readers publish
