---
id: flynnosd install
kind: command
summary: Install flynnosd as a service that starts by itself, or remove it
spec_hash: 51b2b71f8dc54af8
---

# flynnosd install

`flynnosd install` sets FlynnOS up as a background service that starts with the machine and restarts if it stops, and `flynnosd uninstall` takes it away again. You use `install` once on each machine, and again after you move the program or change where its settings or data live. Check the result with `flynnosd status`.

On macOS it makes a launchd user agent, no root needed. On Linux it makes a hardened systemd system service, and that needs root (`sudo`). The options every command takes (`--config`, `--data-dir`, `--log-dir`) are on the [flynnosd](../command/flynnosd.md) page; `install` bakes the ones in force into the service.

## Commands

### flynnosd install
<!-- gem: cli/flynnosd install | 07e8d29e69d3e145 -->

Use: `flynnosd install [--user NAME] [--no-start]`

Installs the service and starts it.

Changes: on macOS it writes `~/Library/LaunchAgents/io.plotnode.flynnosd.plist` and loads it; a copy already loaded is unloaded first. On Linux it creates the service account if it is missing (a system user with no home and no login), makes the data folder private and owned by that account, writes `/etc/systemd/system/flynnosd.service`, reloads systemd and enables the service. If `flynnos-previewd` and `flynnos-preview` sit beside the `flynnosd` program it also installs the preview service. If there is no settings file yet it writes a default one and says so.

It checks the settings file first, so a typo fails here and not at every restart. On Linux it refuses without root, and refuses when the program, the settings file or the data folder is under `/home` or `/root`, which the hardened service cannot see: copy the program to `/usr/local/bin` and use `/etc/flynnos` and `/var/lib/flynnos`. It prints what it did, the data folder, and `check it with: flynnosd status`.

Warning: if the data folder is empty it prints a warning, because starting now creates a new empty history there. If you are moving from another machine, use `--no-start`, then `flynnosd import`, then start the service (see [flynnosd export](../command/flynnosd_export.md)).

```
sudo flynnosd install
```

### flynnosd uninstall
<!-- gem: cli/flynnosd uninstall | f9f6950c85305d16 -->

Use: `flynnosd uninstall`

Stops the service and removes it.

Changes: stops and removes the service files (the launchd plist on macOS; the systemd units, including the preview service, on Linux). Your data folder, your settings file and the Linux service account are kept. On Linux it needs root. If the service was not installed it says `was not installed`.

```
sudo flynnosd uninstall
```

## Options

### flynnosd --user
<!-- gem: cli/flynnosd --user | 29404b11f22614bc -->

Use: `--user` NAME: Linux service account for install (default flynnos)

Belongs to `flynnosd install`. The Linux account the service runs as. It defaults to `flynnos` and is created if it is missing. Pick it once and keep it: the data folder is handed to this account. It has no effect on macOS, where the service runs as you. Any other command refuses the flag.

```
sudo flynnosd install --user flynnos
```

### flynnosd --no-start
<!-- gem: cli/flynnosd --no-start | 48fd7abb852123d4 -->

Use: `--no-start`: install without starting

Belongs to `flynnosd install`. Installs the service but does not start it. On Linux it is enabled to start at boot; on macOS the file is written but not loaded, and a copy already loaded keeps the old settings until it is reloaded. Use it when you must put data in place first, as in a move with `flynnosd import`. Any other command refuses the flag.

```
sudo flynnosd install --no-start
```

## See also

- [flynnosd](../command/flynnosd.md): the options every command takes, and `status`
- [flynnosd export](../command/flynnosd_export.md): move the data to a new machine
