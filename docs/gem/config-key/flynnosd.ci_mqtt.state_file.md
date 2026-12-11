---
id: flynnosd.ci_mqtt.state_file
kind: config-key
summary: flynnosd config key `ci_mqtt.state_file`
spec_hash: 076337a47c416049
---

# flynnosd.ci_mqtt.state_file

The path of PERISCOPE's saved `state.json`, the file the `github` lines of `brief` are built from. Default: the value of `[sextant].periscope_state`. One of the two must be set when `enabled` is true.

Example:

```toml
state_file = "/var/lib/flynnos-periscope/state.json"
```

The file is read, never written, and only for repositories PERISCOPE has finished polling at least once.

Why: PERISCOPE is the one place that talks to GitHub, with its own read-only tokens. This publisher reuses what it measured and needs no GitHub access of its own.
