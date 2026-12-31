---
id: tentacle
kind: command
summary: Kora's probe: the program on each Linux or Mac device that watches it and reports to Kora
spec_hash: 991f8e3a756801eb
---

# tentacle

The Tentacle is Kora's probe: a small program that runs on each Linux or Mac device, watches it, and reports to Kora on ARCADE. It reads logs, services, disks, temperatures, waiting updates and the network, removes secrets from what it read, keeps it in a queue on disk and sends it signed with the device's own key, with a heartbeat every minute. So when a device goes quiet or a disk fills up, Kora can tell you.

It runs no fixes. In the default `warn` mode it only records what it would have done. Orders from Kora reach [tentacle-act](../command/tentacle-act.md) only when the config says `act = "enabled"`, which is off by default.

You do not normally start it: its service does. The config is `/etc/tentacle/tentacle.toml` unless `--config` names another file. Each part that collects can be switched off there, and has its own limit on events per minute. A change to the config needs a restart of the service.

Updates come from [tentacle-fleet](../command/tentacle-fleet.md). A new device waits in Kora until you accept its key by its fingerprint.

## Commands

### tentacle

Runs the probe until it is stopped. `tentacle run` does the same. `--mode observe` collects and sends but makes no plans; `--mode warn` is the default. `--out FILE` is for testing: what would be sent goes to the file instead, one JSON line each, and no config file is needed.

Changes: it writes its state and log folders, makes its device key on first use and sends what it collects to Kora. It changes nothing else on the device.

```
tentacle --config /etc/tentacle/tentacle.toml
tentacle --mode observe
tentacle --out /tmp/tentacle-test.jsonl
```

### tentacle check-config

Reads the config and says whether it is fine, with the device id and the mode. A bad or missing file is named and it exits 2.

Changes: nothing, it only looks.

```
tentacle check-config --config /etc/tentacle/tentacle.toml
```

### tentacle pubkey

Prints the device's public key and its short fingerprint, which is what you compare when you accept the device in Kora.

Changes: makes the device key if there is none yet.

```
tentacle pubkey
```

### tentacle keygen

Writes a new device key to the file you name, for a device whose system disk is read-only. The path must be absolute. It never replaces a file that is there. Then set `key_file` in the config to that path.

Changes: makes one new key file that only its owner can read.

```
tentacle keygen --out /etc/tentacle/device.key
```

### tentacle docker-proxy

A read-only doorway to Docker, run as its own service on Linux and started by its socket, so the probe never needs the powerful `docker` group. It takes no options.

Changes: nothing, it only passes on questions.

```
tentacle docker-proxy
```

`tentacle --version` prints the version and `tentacle --help` the usage. An unknown option exits 2.

## See also

- [tentacle-fleet](../command/tentacle-fleet.md): keeps every device on the newest release
- [tentacle-act](../command/tentacle-act.md): the root helper that could run a signed order
- [The settings for Kora](../settings/flynnosd.kora.md)
