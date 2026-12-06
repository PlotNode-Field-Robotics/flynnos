---
id: flynnosd.device[].native.mqtt
kind: config-key
summary: flynnosd config key `device[].native.mqtt`
spec_hash: 201370f52be04dfb
---

# flynnosd.device[].native.mqtt

`[device.native] mqtt` is `host:port` of an MQTT broker the device uses.

```toml
mqtt = "192.168.1.5:1883"
```

Reserved for plugins that talk MQTT; `linux-host` has no native door.
