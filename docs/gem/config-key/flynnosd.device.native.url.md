---
id: flynnosd.device[].native.url
kind: config-key
summary: flynnosd config key `device[].native.url`
spec_hash: a3712164488db7ec
---

# flynnosd.device[].native.url

`[device.native] url` is the base URL of a device's own API (the native door), `http://` or `https://`, with no user name or password in it.

```toml
[device.native]
url = "http://homeassistant.local:8123"
```

Credentials are never written here: name one with `credential`.
