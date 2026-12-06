---
id: flynnosd.device[].plugin
kind: config-key
summary: flynnosd config key `device[].plugin`
spec_hash: 13651001dbdc5d24
---

# flynnosd.device[].plugin

`[[device]] plugin` picks the plugin that drives the device and decides which ops it offers. Today `linux-host` (a Linux box over ssh).

```toml
plugin = "linux-host"
```

A name this build does not have stops the start. `linux-host` without a CA set up is switched off with a warning instead.
