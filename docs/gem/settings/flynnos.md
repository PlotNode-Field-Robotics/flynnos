---
id: flynnos
kind: settings
summary: flynnos.toml, the one settings file for every machine: its layout, per-machine overrides, devices, the Portal and the nightly copy
spec_hash: e36754bb16dff66b
---

# flynnos

`flynnos.toml` is the one settings file for all your machines. You edit it, and `flynnos apply` turns it into the files the programs really read: `flynnosd.toml` for the service and `portal.toml` for the terminal Portal. You open it whenever you want to change how FlynnOS behaves, add a device, or give one machine a different setting from the others.

The file is at `~/.config/flynnos/flynnos.toml`, unless `FLYNNOS_CONFIG` or `--config` names another. Machines are named by you (for example `arcade` for the server and `mac`); `flynnos` picks the machine from `--machine`, then `FLYNNOS_MACHINE`, then `mac` on a Mac and `arcade` on Linux.

Danger: `flynnos apply` changes the real settings of a running server. Some changes can hurt, and `flynnos apply` makes you say yes to them: the data folder, any `[store]` key, `[service.remote]` (what is reachable from outside), the name of a device credential, and the pop-up terminal's host. Look at the preview first. Add `--try 120` to go back by itself unless you run `flynnos keep`, and `flynnos rollback` puts an earlier generation back.

To change a setting safely: edit the file, run `flynnos check` (it checks the file for every machine against the real programs and refuses anything they would refuse), run `flynnos apply --dry-run`, then `flynnos apply --yes --why "reason"`. Each changed line in the preview says what it needs: LIVE (nothing), RELOAD (reload the Portal), RESTART (restart the service), or NEEDS-YES. Whether a restart is needed depends on the line: add `--restart` to restart the service after it writes. A secret is never written in this file: a key named like a password or token, or a value that looks like a key, is refused and its value is never printed. Put the secret in the secrets store and name it.

## Example

```toml
schema = 1

[home]
time_zone = "America/Phoenix"

[service.log]
level = "info"

[[device]]
id = "nuc"
plugin = "linux-host"
[device.ssh]
host = "nuc.lan.example"

[connectors.arcade]
host = "flynnos@server.example"

[machine.NAME]
runs = ["flynnosd"]
[machine.NAME.service.log]
level = "debug"
```

In the last part, write your own machine's name in place of `NAME`, for example `arcade`.

## Settings

The `[connectors]` part, which tells the terminal Portal how to reach the server, has its own page: [flynnos.connectors](../settings/flynnos.connectors.md).

### schema
<!-- gem: config-key/flynnos.schema | e1c2f04d1ad20d77 -->

Value: integer, required: 1

The version of the file format. It is `1`, and the file must have it, so a future format can be told apart from a typo. Without it, or with any other number, the file is refused.

```toml
schema = 1
```

### home.time_zone
<!-- gem: config-key/flynnos.home.time_zone | cc3f8c277d06f671 -->

Value: IANA zone name, default America/Phoenix; the home time zone for everything

The home time zone, used for how dates and times are shown to people. A zone name from the IANA list, such as `America/Phoenix` (the default, which is UTC-7 all year) or `Europe/Berlin`. Stored times stay in UTC, so changing it never rewrites history. It lives here, not in `[service]`, so there is one place to set it. In the generated `flynnosd.toml` it becomes the service's own `time_zone`. A value in `[service]` named `time_zone` is refused. Needs a service restart.

```toml
[home]
time_zone = "America/Phoenix"
```

### service
<!-- gem: config-key/flynnos.service | d218d86d30add602 -->

Value: table: flynnosd.toml's keys (data_dir, log, health, store, remote, portal, ssh, ha_export, sextant with sextant.ssh_keys, records, up, [[target]]: whatever flynnosd reads) except time_zone and device

Everything the service reads, as one table. It holds the keys of `flynnosd.toml` under `[service]`: `data_dir`, `[service.log]`, `[service.health]`, `[service.store]`, `[service.remote]`, `[service.portal]`, `[service.ssh]`, `[service.ha_export]`, `[service.sextant]`, `[service.records]`, `[service.up]` and the rest. Each key means what it means in `flynnosd.toml`; see [flynnosd](../settings/flynnosd.md) and the pages beside it. The service's own parser checks them, so a key it does not know is refused with its name. The time zone is not here, it is `[home] time_zone`, and devices are `[[device]]`. A change needs a restart, and some are NEEDS-YES.

```toml
[service.log]
level = "debug"
```

### device
<!-- gem: config-key/flynnos.device | 8607a903076aa39a -->

Value: list of [[device]] tables: the devices the hub serves, as in flynnosd.toml

The devices FlynnOS looks after, as `[[device]]` tables with the same keys as in `flynnosd.toml`: `id`, `plugin`, `ssh` and so on. See [flynnosd.device](../settings/flynnosd.device.md). A credential is the name of a secret, never its value. Adding, removing or changing a device is a RESTART line. Changing a credential name is NEEDS-YES.

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
[device.ssh]
host = "nuc.lan.example"
```

### portal
<!-- gem: config-key/flynnos.portal | 472d4963c4a49408 -->

Value: table: [portal.terminal], the pop-up terminal's host

The terminal Portal's own settings. Today the only one is `[portal.terminal]` with its `host`. Do not mix it up with `[service.portal]`, which turns on the web Portal and is a setting of the service (see [flynnosd.portal](../settings/flynnosd.portal.md)). Written into `portal.toml`. Changes are RELOAD lines.

```toml
[portal.terminal]
host = "server.example"
```

### portal.terminal.host
<!-- gem: config-key/flynnos.portal.terminal.host | 431097743a35e6d7 -->

Value: a Host from the owner's ssh config

The server for the terminal Portal's pop-up terminal, a real shell. It is handed to `ssh` as it is, so your own `~/.ssh/config` decides the user, the key and any jump host. Write `user@host` or a `Host` alias from that file. A value that is empty, starts with `-` or holds a space is refused. Danger: this opens a shell on that machine as the user your ssh config picks. In `flynnos apply` a change to it is a NEEDS-YES line.

```toml
[portal.terminal]
host = "server.example"
```

### copy
<!-- gem: config-key/flynnos.copy | ce11c29f905feb8d -->

Value: table: [copy], read by flynnos-copy (the nightly copy): mode, repo_dir, remote, branch, public_repo, door_read, door_write, on_hand_edit, push_retries, switch_marker, state_dir, deploy_key_path, known_hosts_path, sea_ticket, plugin_connector_url; no file is generated from it

The settings of the nightly copy, which `flynnos-copy` reads. It is one table, `[copy]`, and `[machine.NAME.copy]` can lay values over it for one machine. `flynnos apply` checks it but writes no file from it. Every key is optional, and an unknown key is an error that names it.

Danger: with `mode = "write"` the copy commits what changed and pushes it to the repo in `remote`. It never forces a push. The default `mode = "verify"` only compares and writes nothing.

- `mode`: `verify` (default) or `write`.
- `repo_dir` and `state_dir`: absolute paths. The copy's own working clone (default `/var/lib/flynnos-copy/everything-app`) and the folder with its lock, state and `last.json` (default `/var/lib/flynnos-copy`).
- `remote` and `branch`: where it pushes, and the branch (default `main`). Write mode accepts only `git@github.com:<owner>/everything-app.git`.
- `public_repo`: the public repo the F series is read from, read only.
- `door_read` and `door_write`: names of the read-only door alias (default `flynnos-copy-ro`) and of the alias used only for the failure comment (default `flynnos-copy-rw`).
- `on_hand_edit`: `skip_path` (default) leaves a path someone edited by hand alone and writes the rest. `stop` writes nothing.
- `push_retries`: how many times to start over when the push is refused because the repo moved. 1 to 10, default 3.
- `switch_marker`: empty, or `m:<number>`, set once at the switch.
- `deploy_key_path` and `known_hosts_path`: absolute paths of the deploy key and the pinned known_hosts. Only paths: the key itself is never written here.
- `sea_ticket`: empty, or `FT-<number>`, the standing ticket that gets a comment when a run fails.
- `plugin_connector_url`: an `https` address of the remote MCP endpoint, which `flynnos-copy plugin-render` writes into the plugin's connector entry. Empty by default, and with it empty `plugin-render` refuses. A plain host, an optional port and path, no user info, query or fragment.

No restart is needed: `flynnos-copy` reads the file each time it runs.

```toml
[copy]
mode = "verify"
on_hand_edit = "skip_path"
```

### machine.NAME
<!-- gem: config-key/flynnos.machine.NAME | d37b839b6358cb5b -->

Value: table: overrides for one machine; tables merge, scalars and lists replace

Overrides for one machine, named by you. The name is lower-case letters, digits and `-`, starting with a letter, up to 32 characters. It can hold `runs`, `home`, `service`, `device`, `connectors`, `portal` and `copy`. The merge rule is the same for every key: tables merge deeply, and a value or a list in the machine section replaces the base value, so a `[[machine.NAME.device]]` list replaces the whole device list. There are no conditions and no templates. Once the file declares any machine, resolving for a name it does not declare is an error, so a typo does not quietly give you the base settings.

```toml
[machine.NAME.service.log]
level = "debug"
```

Write your own machine's name in place of `NAME`.

### machine.NAME.runs
<!-- gem: config-key/flynnos.machine.NAME.runs | fe9b1fffe2d3fb09 -->

Value: list of flynnosd and portal: which files this machine generates, default both

Which files this machine writes: a list made of `flynnosd` and `portal`. The default is both. The server normally runs only `flynnosd` and your Mac only `portal`, so each writes only its own file. Any other word is refused.

```toml
[machine.NAME]
runs = ["portal"]
```

Write your own machine's name in place of `NAME`.

## See also

- [flynnosd](../settings/flynnosd.md): the keys that go under `[service]`
- [flynnosd.device](../settings/flynnosd.device.md): the keys of a `[[device]]`
- [flynnos.connectors](../settings/flynnos.connectors.md): how the terminal Portal reaches the server
- [flynnosd.portal](../settings/flynnosd.portal.md): the web Portal's settings
