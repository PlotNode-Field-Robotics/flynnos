---
id: flynnosd.ssh
kind: settings
summary: The [ssh] part of the service settings: how the service logs in to other machines, and where SSH keys may be used from
spec_hash: b5a2985e2281f9dc
---

# flynnosd.ssh

The `[ssh]` part of the service settings (`flynnosd.toml`) is for the machines FlynnOS looks after over SSH. The service has its own certificate authority (made by `flynnosd ca init`). When it needs to run something on a managed machine, it signs a short-lived certificate and logs in with it. The settings say which address those certificates are good from, where trusted host keys live, which fixed commands a certificate may run, and which addresses the service may reach. You open this part when you add the first managed machine, or when its address or your network changes.

These settings only matter for devices with `plugin = "linux-host"`. Without `source_address` that plugin is switched off with a warning in the log, and the service still starts.

Danger: a certificate lets this server run a fixed list of commands on a real machine, such as restart a service. Keep `source_address` exact, add only host keys you have checked, and never widen `allowed_from` past your own networks.

Every key is optional. To change a setting safely: edit the file, run `flynnos check`, run `flynnos apply --dry-run`, then `flynnos apply --yes --why "reason"`. The service reads `[ssh]` at start, so a change needs a restart: add `--restart`. In `flynnos.toml` these keys sit under `[service.ssh]`. A value that is not allowed stops the service from starting, and the message names the key. After changing `allow_addresses`, or after adding a device by name, also run `flynnosd install` again (see that setting).

## Example

```toml
[ssh]
source_address = "192.0.2.10"
known_hosts = "/var/lib/flynnos/secrets/known_hosts"
run_dir = "/run/flynnos"
allow_addresses = ["192.0.2.0/24"]
allowed_from = ["192.0.2.0/24", "*.lan.example"]
```

## Settings

### ssh.source_address
<!-- gem: config-key/flynnosd.ssh.source_address | 41e5beb7c37151a2 -->

Value: address(es) of this box as devices see it, comma separated; goes into every cert

This server's address as the managed machines see it, such as `192.0.2.10`. More than one can be listed with commas, and an address block like `192.0.2.0/24` works. It goes into every certificate as `source-address`, so a certificate copied off this machine is useless from anywhere else. It may hold only hex digits and `. : / ,`. It has no default. Without it, `linux-host` devices are not served, and the log says why.

```toml
[ssh]
source_address = "192.0.2.10"
```

### ssh.known_hosts
<!-- gem: config-key/flynnosd.ssh.known_hosts | 83a7d3689b53db6a -->

Value: absolute path, default <data>/secrets/known_hosts

The one file of trusted host keys that `ssh` checks. It must be an absolute path. The default is `secrets/known_hosts` in the data folder. The service connects with strict host key checking, and it ignores your own `~/.ssh` and the system's known hosts files, so only this file counts. A host whose key is not in it is refused. Add a host's key with `ssh-keyscan` only after you have confirmed its fingerprint another way.

```toml
[ssh]
known_hosts = "/var/lib/flynnos/secrets/known_hosts"
```

### ssh.run_dir
<!-- gem: config-key/flynnosd.ssh.run_dir | 1cbee0d61245a580 -->

Value: absolute path for connection sockets, default /run/flynnos; not inside the data dir

A private folder where the service keeps its connection sockets while it works. The default is `/run/flynnos`, which the system service unit creates. It must be an absolute path and short: more than 80 characters will not fit a socket name, and the service then refuses to start with `linux-host` devices. It may not be inside the data folder, because the data folder is exported, unless it is under `secrets/` there. The check uses real paths, so `..` and symlinks do not get around it.

```toml
[ssh]
run_dir = "/run/flynnos"
```

### ssh.ops_command
<!-- gem: config-key/flynnosd.ssh.ops_command | 031206ff968f258e -->

Value: forced command of -ops certs, default /usr/local/bin/flynnos-run ops

The command that certificates for running things (the `-ops` principal) are locked to. On the managed machine it is a small runner, installed from `scripts/flynnos-run`, that accepts only a fixed list of tasks such as status or disk use, and nothing else. The default is `/usr/local/bin/flynnos-run ops`. It is one setting for the whole server, so every managed machine must have the runner at that path. It cannot be empty, and it cannot hold a comma or a control character.

```toml
[ssh]
ops_command = "/usr/local/bin/flynnos-run ops"
```

### ssh.logs_command
<!-- gem: config-key/flynnosd.ssh.logs_command | f740c8f5ea77ab12 -->

Value: forced command of -logs certs, default /usr/local/bin/flynnos-run logs

The command that certificates for reading logs (the `-logs` principal) are locked to. The default is `/usr/local/bin/flynnos-run logs`. Reading logs has its own certificate, so a log reader can never be turned into something that runs a task. The same rules apply as for `ops_command`: not empty, no comma, no control character.

```toml
[ssh]
logs_command = "/usr/local/bin/flynnos-run logs"
```

### ssh.allow_addresses
<!-- gem: config-key/flynnosd.ssh.allow_addresses | 0db7d7b877c2156b -->

Value: list of IPs or CIDRs the service unit may reach besides the devices' own

Extra addresses the service may reach, as IPs or address blocks. On Linux the system service is locked to this machine's own network: it may talk to nothing else. `flynnosd install` opens it only to the addresses of your devices. A device whose host is an IP address is added by itself. A device whose host is a name is looked up at that moment, and a name that does not resolve is warned about. List an address here when a name does not resolve at install time, or when its address may change. Each entry uses only hex digits and `. : /`, up to 64 characters.

The lock is written into the service's unit file once. After you change this list, or add a device, run `flynnosd install` again, or the new address stays blocked.

```toml
[ssh]
allow_addresses = ["192.0.2.0/24"]
```

### ssh.allowed_from
<!-- gem: config-key/flynnosd.ssh.allowed_from | 6e0551d9b8c73edd -->

Value: list of addresses, CIDR blocks or host-name patterns, default empty: where an SSH key line may be pinned to with from= (flynnos bridge doctor warns on any managed line outside it)

The places an SSH key of FlynnOS may be used from. A list of addresses, address blocks or host name patterns (letters, digits, `.`, `-`, `_`, `*` and `?`; no `!`), up to 32 entries. The default is an empty list. Every FlynnOS line in the service user's `authorized_keys` should carry a `from="..."` that stays inside this list. `flynnos bridge doctor` warns about a line with no `from=`, or with one outside the list, and `flynnos bridge keyline` uses the list as its default `from=`. A key stolen from the machine should then only work from your own networks.

This is a check, not a lock. `sshd` itself enforces `from=`, and this list is only what the doctor and the line generator compare against. Anyone who can edit `authorized_keys` can still change it. A `*` in a `from=` is covered only by `*` here, and `?` only by `?` or `*`. Use only your own networks.

```toml
[ssh]
allowed_from = ["192.0.2.0/24", "198.51.100.0/24", "*.lan.example"]
```

## See also

- [flynnosd.device](../settings/flynnosd.device.md): the devices these SSH settings serve
- [flynnosd.store](../settings/flynnosd.store.md): the data folder these paths sit beside
- [flynnosd](../settings/flynnosd.md): the other top-level service settings
