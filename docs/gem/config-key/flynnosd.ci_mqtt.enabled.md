---
id: flynnosd.ci_mqtt.enabled
kind: config-key
summary: flynnosd config key `ci_mqtt.enabled`
spec_hash: 4611e9a59af77256
---

# flynnosd.ci_mqtt.enabled

Turns live CI in Home Assistant on. It is off by default, and while it is off nothing connects anywhere and nothing is read.

Example:

```toml
[ci_mqtt]
enabled = true
host = "mqtt.example"
state_file = "/var/lib/flynnos-periscope/state.json"
```

When on, flynnosd reads PERISCOPE's saved state every `interval_s` seconds and publishes, for each watched repository, how many runs are queued and in progress, which jobs are running (name, workflow and runner label), and the colour of each workflow on the main branch. Only values PERISCOPE really measured are sent, all retained, with an availability topic. Hosted runners have no machine metrics, so none are shown. In `flynnos.toml` it sits under `[service.ci_mqtt]`. Changing it needs a restart of flynnosd.

Why: You want to glance at Home Assistant and see whether the build is busy or red without opening GitHub. Off by default means a fresh install never talks to a broker you did not name.
