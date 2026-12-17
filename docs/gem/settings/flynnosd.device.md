---
id: flynnosd.device
kind: settings
summary: The [[device]] parts of the service settings: which machines and boxes FlynnOS looks after, and how it reaches each one
spec_hash: cd0b3c92f287d63c
---

# flynnosd.device

Each `[[device]]` part of the service settings (`flynnosd.toml`) names one thing FlynnOS looks after and says how to reach it. You add one when you want FlynnOS to check on another Linux machine over SSH, or when you turn on the narrow tools for the server FlynnOS itself runs on. The list is empty by default.

A device has an `id`, a `plugin` that decides what FlynnOS can do with it, and the doors it uses: `[device.ssh]`, `[device.native]`, or the plugin's own table. Today there are two plugins in this build.

- `linux-host`: a Linux machine reached over SSH. It needs `[device.ssh]`, it refuses `[device.native]` and any other table, and it needs the `[ssh]` settings and the certificate authority from `flynnosd ca init` (see [flynnosd.ssh](../settings/flynnosd.ssh.md)).
- `arcade`: the box this service runs on. It runs on this box only, so it refuses `[device.ssh]` and `[device.native]`. It takes its own table, `[device.arcade]`. Only one device may use it.

A password or token is never written in these settings: `flynnos check` refuses a value that looks like one, and a credential is only ever named. A device with an unknown plugin, an unknown key, or a repeated `id` stops the service from starting, and the message names the place, for example `device[0].ssh.host`.

To change a device safely: edit the file, run `flynnos check`, run `flynnos apply --dry-run` to see the lines, then `flynnos apply --yes --why "reason"`. The devices are read once at start, so a change needs a restart: add `--restart`. In `flynnos.toml` the list is `[[device]]` at the top, not under `[service]`. A change to a `credential` name is a NEEDS-YES line; the other device lines are not.

## Example

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
[device.ssh]
host = "nuc.lan.example"
port = 22
user = "flynnos"

[[device]]
id = "arcade"
plugin = "arcade"
[device.arcade]
units = ["flynnosd.service", "sea-backup.service"]
max_lines = 200
```

## Settings

### device[].id
<!-- gem: config-key/flynnosd.device[].id | da9ab26ebbed0330 -->

Value: string, required: the device's id (lower-case words)

The device's name. Required and unique. It is lower-case letters, digits and `-`, starts with a letter, and is at most 32 characters. You use it everywhere the device is named: in `get @device/<id>`, in plans, and in the SSH principals `<id>-ops` and `<id>-logs`. Give one physical machine one entry. Two entries for the same machine are rate-limited separately.

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
```

### device[].plugin
<!-- gem: config-key/flynnosd.device[].plugin | 13651001dbdc5d24 -->

Value: string, required: the plugin that drives it, e.g. linux-host

Which plugin drives the device, and so which tasks it offers. Required. This build has `linux-host` and `arcade`. A name it does not have stops the service from starting. A `linux-host` device with no certificate authority or no `source_address` is switched off with a warning instead.

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
```

### device[].ssh.host
<!-- gem: config-key/flynnosd.device[].ssh.host | 632f01b02d6999b0 -->

Value: host name or address, required for the ssh door

The host name or address FlynnOS connects to over SSH. Required for the SSH door. It may hold letters, digits and `. - : _`, and may not be empty or start with `-`. Its host key must be in the `known_hosts` file, and the address must be one the service is allowed to reach: `flynnosd install` adds a device's address to the allowed list, and a name is looked up at that moment.

```toml
[[device]]
id = "nuc"
plugin = "linux-host"
[device.ssh]
host = "nuc.lan.example"
```

### device[].ssh.port
<!-- gem: config-key/flynnosd.device[].ssh.port | b3f723736e20b803 -->

Value: 1..65535, default 22

The SSH port, from 1 to 65535. The default is 22.

```toml
[device.ssh]
host = "nuc.lan.example"
port = 2222
```

### device[].ssh.user
<!-- gem: config-key/flynnosd.device[].ssh.user | 784a954bb4f9e2ee -->

Value: login name the certs log in as, default flynnos

The login on the device that the certificates are made for. The device maps the principals `<id>-ops` and `<id>-logs` to it. The default is `flynnos`. A lower-case login name: letters, digits, `_` and `-`, starting with a letter or `_`, up to 32 characters. It should be an ordinary account that has no other use: the locked command is all a certificate lets it run.

```toml
[device.ssh]
host = "nuc.lan.example"
user = "flynnos"
```

### device[].native.url
<!-- gem: config-key/flynnosd.device[].native.url | a3712164488db7ec -->

Value: http(s) base URL, no user info

The web address of a device's own interface, starting with `http://` or `https://`, with no user name or password in it. The parser accepts it, and the Up checker and `flynnosd install` read the host and port from it. But in this build neither plugin accepts a `[device.native]` section, so a device that has one is refused at start. It is for plugins that talk to a device's own interface.

```toml
[device.native]
url = "http://device.lan.example:8123"
```

### device[].native.mcp
<!-- gem: config-key/flynnosd.device[].native.mcp | 303c2d523cae90ed -->

Value: path of the device's MCP endpoint

The path of the device's MCP address on its own interface, for example `/api/mcp`. It must start with `/` and hold no spaces. The same limit applies as for `native.url`: no plugin in this build accepts a `[device.native]` section yet.

```toml
[device.native]
mcp = "/api/mcp"
```

### device[].native.mqtt
<!-- gem: config-key/flynnosd.device[].native.mqtt | 201370f52be04dfb -->

Value: host:port of an MQTT broker

The address of an MQTT broker the device uses, as `host:port`, with a port from 1 to 65535. It is reserved for plugins that talk MQTT. No plugin in this build accepts `[device.native]`.

```toml
[device.native]
mqtt = "broker.lan.example:1883"
```

### device[].native.credential
<!-- gem: config-key/flynnosd.device[].native.credential | 3658110ac131868b -->

Value: name of a secret in the store, never the value

The name of a secret in the secrets store (add one with `flynnosd secrets add`) that is used to log in to the device. It is the name, never the value: letters, digits, `.`, `_` and `-`, up to 64 characters, starting with a letter or digit. A config file with a value in it would be copied and backed up, and a name leaks nothing. If the plugin lists the credentials it uses, a name outside that list is refused. In `flynnos apply` a change to a credential name is a NEEDS-YES line. No plugin in this build accepts `[device.native]` yet.

```toml
[device.native]
credential = "device.admin-token"
```

### device[].arcade.units
<!-- gem: config-key/flynnosd.device[].arcade.units | 37fa6825b84ab18f -->

Value: list of systemd unit names the arcade tools may read (logs, status); default FlynnOS's own units

The only systemd units the narrow tools `arcade.logs.tail` and `arcade.service.status` may name. A unit not on the list is refused before anything runs, with `not_permitted`. Each entry is a full unit name with its type (`.service`, `.timer`, `.socket`), up to 32 of them, with no repeats. Without the key the list is FlynnOS's own units: flynnosd, flynnos-preview (service and socket), flynnos-periscope, flynnos-copy (service and timer) and sea-backup (service and timer).

The tools are for checking on FlynnOS, not for reading anything on the box, so adding a unit is a decision for the owner, made with `flynnos apply`.

```toml
[[device]]
id = "arcade"
plugin = "arcade"
[device.arcade]
units = ["flynnosd.service", "flynnos-preview.service", "sea-backup.service"]
```

### device[].arcade.max_lines
<!-- gem: config-key/flynnosd.device[].arcade.max_lines | fa65534b8aa726ff -->

Value: 1..500, default 200: the most log lines one arcade.logs.tail returns

The most journal lines one `arcade.logs.tail` call returns, from 1 to 500. The default is 200. A call that asks for more gets this many and `capped: true`. Whatever the count, the text is also cut to about 7000 characters, oldest lines first, and every line to 400 characters, so one call can never flood a chat.

```toml
[device.arcade]
max_lines = 200
```

### device[].arcade.backup_unit
<!-- gem: config-key/flynnosd.device[].arcade.backup_unit | 3f4cf4ebe259f884 -->

Value: a .service unit, default sea-backup.service: what arcade.backup.now starts

The systemd unit that `arcade.backup.now` starts. The default is `sea-backup.service`, the nightly backup job. Starting it stops the service for a few seconds while the history is exported and checked, then starts it again, so the connection may drop. It must be a `.service` unit. The task takes no arguments, so this setting alone decides what runs. The service's user needs a polkit rule that lets it start exactly this unit; without it the task fails with `not_permitted` and says so.

```toml
[device.arcade]
backup_unit = "sea-backup.service"
```

### device[].arcade.backup_dir
<!-- gem: config-key/flynnosd.device[].arcade.backup_dir | d0e6992a1b1f3bf0 -->

Value: absolute path, default /var/backups/flynnos: where the nightly backups are

The folder where the nightly backups land. An absolute path, up to 200 characters. The default is `/var/backups/flynnos`. Before it starts a new backup, `arcade.backup.now` shows the newest `sea-YYYY-MM-DD.flynnosx` file in this folder in its preview, so you can see what the last good backup is.

```toml
[device.arcade]
backup_dir = "/var/backups/flynnos"
```

### device[].arcade.bin_dir
<!-- gem: config-key/flynnosd.device[].arcade.bin_dir | f4269baf81f8a810 -->

Value: absolute path, default /usr/local/bin: where deploys install binaries and .prev

The folder where an update (`scripts/arcade-update.sh`) installs the programs, keeping the previous copies as `<name>.prev`. An absolute path, up to 200 characters. The default is `/usr/local/bin`. `arcade.deploy.status` looks here to say whether a rollback is ready and whether the running service is the installed file.

```toml
[device.arcade]
bin_dir = "/usr/local/bin"
```

### device[].arcade.deploy_state
<!-- gem: config-key/flynnosd.device[].arcade.deploy_state | 50d5805fc0c97e19 -->

Value: absolute path, default /usr/local/share/flynnos/arcade-build: the last deploy's build

The file an update writes when it finishes, holding the build's commit and time as `<sha> <epoch>`. An absolute path, up to 200 characters. The default is `/usr/local/share/flynnos/arcade-build`. `arcade.deploy.status` reads it for the installed build, and the file's own modified time is the last update. If there is no file, no update was recorded on this box.

```toml
[device.arcade]
deploy_state = "/usr/local/share/flynnos/arcade-build"
```

## See also

- [flynnosd.ssh](../settings/flynnosd.ssh.md): the certificates, host keys and addresses a `linux-host` device uses
- [flynnos](../settings/flynnos.md): where `[[device]]` goes in `flynnos.toml`
