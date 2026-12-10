---
id: flynnosd.portal.cert_warn_days
kind: config-key
summary: flynnosd config key `portal.cert_warn_days`
spec_hash: 78a2cc0931d5ce14
---

# flynnosd.portal.cert_warn_days

`[portal] cert_warn_days` is how few days the Portal certificate may have left before the health check warns. A whole number from 1 to 60; default 14. It only matters with `portal.cert_dir` set.

```toml
[portal]
listen = "127.0.0.1:8791"
cert_dir = "/var/lib/caddy/.local/share/caddy/certificates"
cert_warn_days = 21
```

Caddy renews when about a third of the lifetime is left (about 30 days on a 90-day certificate, about 21 on a 64-day one). A warning at 14 days therefore means at least one renewal already failed. Raise the number to hear about it earlier.

Why: so the warning comes while there is still time to fix the renewal.
