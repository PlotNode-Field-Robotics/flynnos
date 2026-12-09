---
id: flynnosd check-config
kind: cli
summary: flynnosd check-config
spec_hash: 094ca521541d4f46
---

# flynnosd check-config

Checks the config file the service would start with, without starting it or touching the data dir. It picks the file the same way `run` does (`--config`, `FLYNNOS_CONFIG`, the config dir, and on Linux the system file when the per-user one is missing) and uses the same parser and checks. On success it prints `ok: <file>` and exits 0. On a problem it prints the same error `run` would stop with and exits 1.

```
flynnosd check-config
flynnosd check-config --config /etc/flynnos/flynnosd.toml
sudo -u flynnos flynnosd check-config
```

Why: a bad key or an unlisted-by-design name (for example a `remote-` name in `[sextant] principals`) used to show up only when the service failed to restart. Run this after editing the file and before restarting.
