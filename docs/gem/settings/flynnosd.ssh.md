---
id: flynnosd.ssh
kind: settings
summary: The [ssh] part of the service settings: which addresses the service may reach, and where SSH keys may be used from
spec_hash: b5a2985e2281f9dc
---

# flynnosd.ssh

The `[ssh]` part of the service settings (`flynnosd.toml`) holds two lists (which extra addresses the service may reach, and where an SSH key of FlynnOS may be used from) and one number for the device waiting line. You open this part when your network changes, or when a machine the service must reach has no fixed address.

The `device` tool does not read the lists to log in. It has its own device list and its own key.

Five older keys, `source_address`, `known_hosts`, `run_dir`, `ops_command` and `logs_command`, belonged to a removed way of reaching machines with certificates. A file that still has them works: the service ignores them and names them in one warning line in its log at start. Delete them when you next edit the file.

Danger: never widen `allowed_from` past your own networks.

Every key is optional. To change a setting safely: edit the file, run `flynnos check`, run `flynnos apply --dry-run`, then `flynnos apply --yes --why "reason"`. The service reads `[ssh]` at start, so a change needs a restart: add `--restart`. In `flynnos.toml` these keys sit under `[service.ssh]`. A value that is not allowed stops the service from starting, and the message names the key. After changing `allow_addresses`, or after adding a device by name, also run `flynnosd install` again (see that setting).

## Example

```toml
[ssh]
allow_addresses = ["192.0.2.0/24"]
allowed_from = ["192.0.2.0/24", "*.lan.example"]
```

## Settings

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

### ssh.device_at_once
<!-- gem: config-key/flynnosd.ssh.device_at_once | 390edcd5cc97c339 -->

Value: number 1..4, default 2: how many commands of the device tool are sent to one device at once; more wait in line

How many commands of the [device](../mcp-tool/device.md) tool are sent to one device at the same moment. The rest wait in line, in order, and the sessions take turns. It is a number from 1 to 4; the default is 2. A higher number can make a device refuse connections (`ssh ended with 255`). The service reads it at start, so a change needs a restart.

```toml
[ssh]
device_at_once = 2
```

## See also

- [flynnosd.device](../settings/flynnosd.device.md): the devices named in the settings file
- [flynnosd.store](../settings/flynnosd.store.md): the data folder
- [flynnosd](../settings/flynnosd.md): the other top-level service settings
