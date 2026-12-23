---
id: flynnosd
kind: command
summary: flynnosd: run it, look at it, and the options every command takes
spec_hash: 876851539c4d574c
---

# flynnosd

`flynnosd` is the FlynnOS service: the one program that keeps the ledger, serves the Portal and talks to your devices. This page is for the everyday things you do with it: see whether it is running, see where it keeps its files, check its settings file before a restart, and make the key that signs the anchor card. The service itself is started for you by launchd (macOS) or systemd (Linux); you rarely type `run`.

Other `flynnosd` commands have their own pages: [install and uninstall](../command/flynnosd_install.md), [export, import and verify](../command/flynnosd_export.md), and `grants`, `secrets` and `owner`.

Exit codes are the same for every command: 0 for ok, 1 for a failure, 2 for wrong usage (an unknown flag or command, a missing argument), and 3 when `status` finds nothing running.

The options below can come before or after the command. They decide which settings file and which folders a command uses.

## Commands

### flynnosd run
<!-- gem: cli/flynnosd run | a7204ab716c148f1 -->

Use: `flynnosd run`

Runs the service in the foreground. This is what launchd and systemd start; you would only type it to watch the service in a terminal.

Changes: it is the service: it opens the data folder, takes its lock, writes the ledger and listens on the addresses in the settings file.

It refuses to start when another copy already holds the data folder (the error says so), when the folder holds an unfinished import (`IMPORT-INCOMPLETE`), and when the settings file has a mistake. A settings file that does not exist is not a mistake: the defaults are used.

```
flynnosd run --config /etc/flynnos/flynnosd.toml --data-dir /var/lib/flynnos
```

### flynnosd status
<!-- gem: cli/flynnosd status | e312792de31ca5e9 -->

Use: `flynnosd status`

Shows whether the service is installed and running, and asks its health page how it is.

Changes: nothing, it only looks.

It prints the data folder, the settings file, the time zone with the time now, one line from the service manager (`installed`, `running`, the process number) and one `health:` line with what the health page answered. If the Portal certificate is close to running out, or already has, a `warning:` line follows. Exit 0 means the health page answered; exit 3 means nothing answered, so the service is not running; exit 4 means it answered that the store is read-only. With `health` turned off in the settings, it looks for a live process in the data folder's lock file instead. The health page says `"status":"read_only"` with a `reason` when the service takes no writes: a write to disk failed, or the disk was full at start. It still serves reads; free disk space if needed, then restart it. A `warning:` line says so too.

```
flynnosd status
```

```
data dir: /var/lib/flynnos
config:   /etc/flynnos/flynnosd.toml
time zone: UTC (now 2026-12-13T09:15:02.000+00:00)
service:  systemd (installed, running, pid 812)
health:   {"status":"ok","version":"0.1.0","uptime_s":86400,"records":1204,"head_seq":1203,"card":"signed"}
```

### flynnosd paths
<!-- gem: cli/flynnosd paths | ae82cc1f6f7f56fb -->

Use: `flynnosd paths`

Prints the settings file, the folders and the time zone this command would use, so you can check which ones a flag or an environment variable picked.

Changes: nothing, it only looks.

```
flynnosd paths --data-dir /srv/flynnos-data
```

```
config_file=/etc/flynnos/flynnosd.toml
config_dir=/etc/flynnos
data_dir=/srv/flynnos-data
log_dir=/var/log/flynnos
time_zone=UTC
```

### flynnosd check-config
<!-- gem: cli/flynnosd check-config | 094ca521541d4f46 -->

Use: `flynnosd check-config`

Checks the settings file the service would start with, without starting anything and without touching the data folder. Run it after you edit the file and before you restart.

Changes: nothing, it only looks.

It picks the file the same way `run` does (see `--config` below) and uses the same parser and the same checks. On success it prints `ok: <file>` and exits 0. On a problem it prints the error `run` would stop with and exits 1. A file that does not exist counts as ok: the defaults apply.

```
flynnosd check-config --config /etc/flynnos/flynnosd.toml
```

```
ok: /etc/flynnos/flynnosd.toml
```

### flynnosd sextant keygen
<!-- gem: cli/flynnosd sextant keygen | 77adc8f071d30bc1 -->

Use: `flynnosd sextant keygen [--rotate]`

Makes the key that signs the anchor card, and keeps its secret part in the secrets store on this machine.

Changes: adds one secret to the secrets store, named by `card_key` in the `[sextant]` settings (default `sextant-card-key`). With `--rotate` it replaces that secret and keeps the old public key.

Run it as the service's user (`sudo -u flynnos flynnosd sextant keygen`), not as plain root. Files root makes in the secrets store belong to root, and the service could not read them. It prints only the key id (`kid`) and the public key. The secret part is never printed, logged or put in a readable file.

If a key exists, plain `keygen` refuses and tells you its `kid`. `--rotate` replaces it. Cards signed with the old key then stop verifying against the new one, so treat a rotation as a deliberate step. The old public key is kept twice: as `<card_key>-retired` in the secrets store, which `flynnosd verify` trusts for checkpoints signed before the rotation, and as `prev` in `sextant/card-keys.json` in the data folder, which is shown but never trusted.

The service reads the key when it starts: restart it, then `flynnosd status` shows `"card":"signed"`. With no key the card is served unsigned and status shows `"card":"unsigned"`. Secrets are not exported or backed up, so after a restore you make a new key (a new `kid`).

```
sudo -u flynnos flynnosd sextant keygen
sudo -u flynnos flynnosd sextant keygen --rotate
```

### flynnosd help
<!-- gem: cli/flynnosd help | 9f66d4af0c5f6e1c -->

Use: `flynnosd help`

Prints every command and option with one line about each.

Changes: nothing, it only prints.

`-h` and `--help` do the same. With no command at all, `flynnosd` prints `missing command (try flynnosd help)` and exits 2.

```
flynnosd help
```

### flynnosd version
<!-- gem: cli/flynnosd version | daff7ad822dc972f -->

Use: `flynnosd version`

Prints the program's name and version, so you can tell which build is installed.

Changes: nothing, it only prints.

`-V` and `--version` do the same.

```
flynnosd version
```

```
flynnosd 0.1.0
```

## Options

### flynnosd --config
<!-- gem: cli/flynnosd --config | 96f8922e2da804cd -->

Use: `--config` FILE: the config file

The settings file to use, `flynnosd.toml`. Without it, `flynnosd` uses the `FLYNNOS_CONFIG` environment variable, and then `flynnosd.toml` in the config folder.

On Linux there is one more step: when that file is missing and `/etc/flynnos/flynnosd.toml` exists, the system file is used. That way `sudo -u flynnos flynnosd status` reads the same settings as the service. Naming a file with `--config` or `FLYNNOS_CONFIG`, or a folder with `--config-dir` or `FLYNNOS_CONFIG_DIR`, turns that fallback off. A file that does not exist means all defaults.

```
flynnosd check-config --config ./test-flynnosd.toml
```

### flynnosd --config-dir
<!-- gem: cli/flynnosd --config-dir | 81aed1889f2a0746 -->

Use: `--config-dir` DIR: the config dir

The folder that holds `flynnosd.toml`. Without it, `FLYNNOS_CONFIG_DIR`, and then the usual place: `~/Library/Application Support/FlynnOS` on macOS, `/etc/flynnos` on Linux when run as root, and `$XDG_CONFIG_HOME/flynnos` (default `~/.config/flynnos`) for other Linux users. Giving it turns off the Linux system-file fallback described under `--config`.

```
flynnosd paths --config-dir /srv/flynnos-config
```

### flynnosd --data-dir
<!-- gem: cli/flynnosd --data-dir | 6b5dbcbd1ec3423c -->

Use: `--data-dir` DIR: the data dir; beats the config file

The folder where the ledger and everything else FlynnOS remembers lives. It is the folder `export` copies and `verify` checks, so point it at the right one.

The order, strongest first: `--data-dir`, the `FLYNNOS_DATA_DIR` variable, `data_dir` in the settings file, then the folder the installed Linux service uses (only when the system settings file is in use), then `/var/lib/flynnos` on Linux, and last the usual place: `~/Library/Application Support/FlynnOS/data` on macOS, `$XDG_DATA_HOME/flynnos` (default `~/.local/share/flynnos`) for a normal Linux user.

```
sudo -u flynnos flynnosd verify --data-dir /var/lib/flynnos
```

### flynnosd --log-dir
<!-- gem: cli/flynnosd --log-dir | 7bffe77d0e801f25 -->

Use: `--log-dir` DIR: the log dir

The folder for the service's log file. Without it, `FLYNNOS_LOG_DIR`, and then `~/Library/Logs/FlynnOS` on macOS, `/var/log/flynnos` on Linux as root, and `$XDG_STATE_HOME/flynnos/log` for other Linux users. Only the macOS service writes a file there (`flynnosd.log`); the Linux service logs to the system journal in the `flynnos` namespace. `flynnosd paths` shows the folder in use.

```
flynnosd paths --log-dir /tmp/flynnos-logs
```

### flynnosd --rotate
<!-- gem: cli/flynnosd --rotate | f29ef1b8c589f39d -->

Use: `--rotate`: sextant keygen, replace the card key and keep the old public key listed

Belongs to `flynnosd sextant keygen`. Replaces the existing card signing key instead of refusing, and keeps the old public key listed as `prev`. With no key yet it simply makes one. Any other command refuses the flag (`--rotate does not apply to ...`). Read the warning under `keygen`: cards signed with the old key stop verifying against the new one.

```
sudo -u flynnos flynnosd sextant keygen --rotate
```

## See also

- [flynnosd install](../command/flynnosd_install.md): put the service on this machine
- [flynnosd export](../command/flynnosd_export.md): copy, restore and check the data folder
