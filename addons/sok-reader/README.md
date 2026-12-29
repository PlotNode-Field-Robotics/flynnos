# SOK Reader (Home Assistant add-on)

Reads one **SOK SK48V100** battery (a PACE battery computer) over its RS-232
port and publishes it to Home Assistant through MQTT discovery: voltage,
current, charge, all 16 cells, temperatures, cycles, which protection is on, and
whether the battery allows charging and discharging.

**It only reads.** The program can build two requests, both of which ask for
data, and it listens to no commands.

## Cable

The battery's `RS232` socket is the small phone-type one, not the RJ45 sockets
beside it. Real RS-232 levels, 9600 baud, 8N1. Socket pin 3 = battery sends,
4 = battery receives, 5 = ground. Use an isolated USB to RS-232 adapter.

## Options

| option | default | meaning |
|---|---|---|
| `name` | SOK battery | The device name in Home Assistant. |
| `port` | required | The adapter's `/dev/serial/by-id/...` path, not `/dev/ttyUSB0`. |
| `address` | 15 | From the battery's four `ADS` switches: all on is 15, all off is 0. |
| `poll_interval_s` | 10 | Seconds between readings. |

After moving the USB cable to another socket, restart the add-on.

## When it does not read

Three missed readings in a row mark every entity unavailable. The log says why.
Test by hand with `sok-reader --config /data/options.json --once`.

## Images

Built on GitHub; see [`../README.md`](../README.md).
