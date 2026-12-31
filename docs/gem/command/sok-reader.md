---
id: sok-reader
kind: command
summary: Reads a SOK 48 V battery over a serial cable and shows it in Home Assistant; it only reads
spec_hash: 6d2ca20156a98bab
---

# sok-reader

`sok-reader` reads one SOK SK48V100 battery over its serial (RS-232) port and publishes it to Home Assistant: voltage, current, charge, all 16 cells, temperatures, cycles, protections, and whether the battery allows charging and discharging. It only reads. It can build two requests, both asking for data, and it takes no commands.

It usually runs as the Home Assistant app "SOK Reader". There you give the serial port, the battery's address (15 unless its switches were changed) and how often to read. Three missed readings in a row mark every value unavailable.

## Commands

### sok-reader

Runs the service with the options file named by `--config`.

Changes: nothing on the battery. It publishes readings.

```
sok-reader --config /data/options.json
```

### sok-reader --once

Reads once, prints the reading and exits, to test the cable. It is given after the config file.

Changes: nothing, it only reads.

```
sok-reader --config /data/options.json --once
```

`sok-reader --version` prints the version. Anything else, `--help` too, prints the usage and exits 2.

## See also

- [eg4-reader](../command/eg4-reader.md): the reader for the inverters
- [home_assistant](../mcp-tool/home_assistant.md): look at what these readers publish
