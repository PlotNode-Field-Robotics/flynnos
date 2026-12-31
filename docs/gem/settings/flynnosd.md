---
id: flynnosd
kind: settings
summary: The first part of the service settings: where the data lives, the time zone, the log and the health page
spec_hash: 869101e22dd51fd7
---

# flynnosd

`flynnosd.toml` is the settings file of the FlynnOS service. This page covers its top part: the folder where all the data lives, the time zone, how the service writes its log, and the small health page that says whether it is running. The other parts of the file have their own pages (see below). Every key is optional and the defaults work, so you open this part mostly to change the time zone or to find the health address.

If you use `flynnos.toml`, you do not edit `flynnosd.toml`. `flynnos apply` writes it for you from the `[service]` part of `flynnos.toml`. There the same keys sit under `[service]` (`[service.log]`, `[service.health]`), and the time zone sits under `[home]` as `time_zone`.

To change a setting safely: edit the file, run `flynnos check` to see if it is allowed, run `flynnos apply --dry-run` to see which lines change, then `flynnos apply --yes --why "reason"`. Every key here is read once, when the service starts, so a change needs a restart: add `--restart` to `flynnos apply`. A value that is not allowed stops the service from starting, and the message names the key. An unknown key is refused too, so a typo is never silently ignored. `flynnosd check-config` checks a file without starting anything.

## Example

```toml
data_dir = "/var/lib/flynnos"
time_zone = "America/Phoenix"

[log]
level = "info"
format = "json"

[health]
enabled = true
listen = "127.0.0.1:7870"
```

## Settings

### data_dir
<!-- gem: config-key/flynnosd.data_dir | 137c1a78181cbd11 -->

Value: absolute path; flag and env override it

The folder that holds everything the service keeps: the history, the signed checkpoints, the secrets and your uploads. It is the thing you copy to move to another machine. It must be an absolute path. If you leave it out, the service uses the usual place for the system: `/var/lib/flynnos` for the system service on Linux, `~/Library/Application Support/FlynnOS/data` on a Mac. `flynnosd paths` prints what is in use.

Danger: changing this does not move anything. The service looks in the new folder, finds nothing and starts a new, empty history, while the old data sits untouched in the old folder. To move, run `flynnosd export` first and `flynnosd import` into the new empty folder. In `flynnos apply` a change to `data_dir` is a NEEDS-YES line. The `--data-dir` flag and the `FLYNNOS_DATA_DIR` variable beat this setting.

```toml
data_dir = "/srv/flynnos"
```

### health.enabled
<!-- gem: config-key/flynnosd.health.enabled | 71dbf46468f3270f -->

Value: bool, default true

Whether the service serves its health page. The default is `true`. Leave it on: `flynnosd status` uses the page to tell if the service answers. With `false`, `flynnosd status` can only say that the config turns it off, and whether a process is recorded in the data folder's lock.

```toml
[health]
enabled = true
```

### health.listen
<!-- gem: config-key/flynnosd.health.listen | 40b0d123557c0293 -->

Value: address, default 127.0.0.1:7870

The address and port of the health page, such as `127.0.0.1:7870`, which is the default. A request for `/health` answers with one line of JSON: whether the service is `ok`, still `starting`, `degraded` (a ledger record could not be read back, and `ledger_read_error` says which) or `read_only` (it takes no writes, and a `reason` says why), its version, how long it has been up, how many records it holds, the newest record number and the state of the signed card. If the Portal certificate watch is on, it also says how many days the certificate has left. The page changes nothing.

Keep it on `127.0.0.1`. If you give an address that is not on this machine, the service still starts but logs a warning, because anyone who can reach it can read it. If the address is already in use or not valid, the service does not start. `/system` on the same port shows the machine's status, and answers only when both the listener and the caller are on this machine.

A caller on this machine must also ask for it by a local name: `localhost`, or a loopback address such as `127.0.0.1` or `[::1]`, with any port. Any other name is refused (421), so a web page cannot point its own name at this machine and read it. A request that names no host is answered. If your own script calls the page by the machine's name over loopback, change it to `localhost`.

```toml
[health]
listen = "127.0.0.1:7870"
```

### log.format
<!-- gem: config-key/flynnosd.log.format | 7cfdd45c6afb63f8 -->

Value: json|text, default json

How each log line is written: `json` (the default) is one JSON object per line, easy for programs to read, with the time in UTC and an `offset` field for your time zone. `text` is plain words for a person, with your local time and offset. The service writes its log to standard error, which the system service manager (systemd or launchd) collects into the journal or a log file. Any other value is refused.

```toml
[log]
format = "text"
```

### log.level
<!-- gem: config-key/flynnosd.log.level | 3233d8d0e84045d5 -->

Value: error|warn|info|debug, default info

How much the service says. The levels, from least to most, are `error`, `warn`, `info` (the default) and `debug`. A level shows itself and everything less chatty. Raise it to `debug` for a while when something does not behave, and put it back, because it makes the log much longer. Any other value is refused.

```toml
[log]
level = "debug"
```

### memory.trim
<!-- gem: config-key/flynnosd.memory.trim | 839656bda4c3df88 -->

Value: bool, default true: hand freed memory back to the system now and then (Linux with glibc); false never trims

Whether the service hands freed memory back to the system now and then. The default is `true`. Linux keeps the pages a program has freed inside the program, so without this the service stays as large as its busiest moment. The first trim is a minute after start. The log gets one `memory trimmed` line for it, and another only when resident memory has moved by 16 MiB or more since the last line. `get @system` shows the last trim as `service_limits.memory.last_trim`.

A trim makes other work in the service wait for a moment. If you see short stalls, set `false`. The separate limit of two memory arenas stays either way. It does nothing on a Mac.

```toml
[memory]
trim = false
```

### memory.trim_every_s
<!-- gem: config-key/flynnosd.memory.trim_every_s | 46a8725b7e170819 -->

Value: 60..3600 seconds, default 300: the time between two trims

How many seconds pass between two trims. Default 300 (five minutes), from 60 to 3600. A shorter time gives memory back sooner and costs more work. It has no effect while `memory.trim` is `false`.

```toml
[memory]
trim_every_s = 900
```

### time_zone
<!-- gem: config-key/flynnosd.time_zone | 74b84a5eb15197e9 -->

Value: IANA zone name, default America/Phoenix

The home time zone: how dates and times are shown to people. It is a zone name from the IANA list, like `America/Phoenix` (the default, which is UTC-7 all year) or `Europe/Berlin`, and `UTC` also works. Short names such as `MST` and plain offsets such as `-07:00` are refused. It sets the time shown by `flynnosd status` and in text log lines, and the date the service uses as "today" for tickets and assets. Stored times stay in UTC, so changing it never rewrites history. In `flynnos.toml` it is `[home] time_zone`, and not under `[service]`.

```toml
time_zone = "Europe/Berlin"
```

## See also

- [flynnosd.store](../settings/flynnosd.store.md): how the history is written, checked and signed
- [flynnosd.portal](../settings/flynnosd.portal.md): the Portal part
- [flynnosd.ssh](../settings/flynnosd.ssh.md): the addresses the service may reach and where SSH keys may be used from
- [flynnosd.device](../settings/flynnosd.device.md): the devices this service looks after
- [flynnos](../settings/flynnos.md): the single file that makes all of these
