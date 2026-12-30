---
id: eero-reader
kind: command
summary: Reads the eero home network from eero's cloud and shows it in Home Assistant; it only reads
spec_hash: f84f457c9e96cdcc
---

# eero-reader

`eero-reader` asks eero's cloud about your home network and publishes it to Home Assistant: whether the internet is up, each eero node, and each device as home or away. It only reads: it cannot pause a device, restart an eero or start a speed test. It uses eero's unofficial interface, so eero can change it without notice.

It runs as the Home Assistant app "eero Reader" or as a service on ARCADE. Run only one of the two. It needs a login once, with a code eero sends you; Flynn does that himself. The saved session is never printed. If eero drops it, the status sensor says `login_required` until someone logs in again.

## Commands

### eero-reader run

Runs the service. `run` may be left out. It needs `--config`.

Changes: nothing on your network. It publishes readings.

```
eero-reader run --config /etc/flynnos/eero-reader.toml
```

### eero-reader login

Asks for the phone or email of an eero admin and then the code eero sends, and saves the session. `--session-file` puts it somewhere else than the config says. Amazon sign-in accounts do not work.

Changes: writes the session file.

```
eero-reader login --config /etc/flynnos/eero-reader.toml
```

### eero-reader once

Asks eero once and prints a short summary: the network, each eero node and counts of devices, with no hardware addresses. `--topology` also prints the whole map of the network, which does hold device names and hardware addresses, so do not paste it anywhere public.

Changes: nothing on your network.

```
eero-reader once --config /etc/flynnos/eero-reader.toml
```

### eero-reader login-step

Used by the Home Assistant app: it acts on the login boxes in the app's options and prints one word saying how far the login got.

Changes: may write the session file.

```
eero-reader login-step --config /data/options.json
```

`eero-reader --help` prints the usage and `eero-reader --version` the version.

## See also

- [home_assistant](../mcp-tool/home_assistant.md): look at what these readers publish
