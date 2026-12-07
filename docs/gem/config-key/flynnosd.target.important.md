---
id: flynnosd.target[].important
kind: config-key
summary: flynnosd config key `target[].important`
spec_hash: 0af7e0ba7d6a78f8
---

# flynnosd.target[].important

`[[target]] important` marks a target whose being down matters: after `down_alert_s` it puts a question in "waiting on Flynn".

```toml
[[target]]
id = "ha-yellow"
important = true
```

Default false (the examples ARCADE and ha-yellow are important). Important targets also sort first within a state.
