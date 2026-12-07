---
id: flynnos.device
kind: config-key
summary: flynnos config key `device`
spec_hash: 8607a903076aa39a
---

# flynnos.device

The devices the hub serves, as `[[device]]` tables, with the same keys as in flynnosd.toml (`id`, `plugin`, `native.*`, `ssh.*`; see the `flynnosd.device[]` pages). A credential is the name of a secret, never its value.

```toml
[[device]]
id = "ha"
plugin = "linux-host"
[device.ssh]
host = "ha.example"
```

Adding, removing or changing a device is a NEEDS-YES line in the preview.
