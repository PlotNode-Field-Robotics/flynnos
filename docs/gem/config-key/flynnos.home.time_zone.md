---
id: flynnos.home.time_zone
kind: config-key
summary: flynnos config key `home.time_zone`
spec_hash: cc3f8c277d06f671
---

# flynnos.home.time_zone

The home time zone: how dates and times are shown to people everywhere in FlynnOS. An IANA name; the default is America/Phoenix, which is UTC-7 all year. Stored times stay UTC, so changing it never rewrites history.

```toml
[home]
time_zone = "America/Phoenix"
```

It lives here and not in `[service]` so there is one place to set it. The generated flynnosd.toml gets it as its own `time_zone`.
