---
id: flynnosd.portal.cert_dir
kind: config-key
summary: flynnosd config key `portal.cert_dir`
spec_hash: b9533c191e5af68b
---

# flynnosd.portal.cert_dir

`[portal] cert_dir` is the folder where Caddy keeps the certificates it obtains (its `certificates` storage folder; on a default Linux install, under the Caddy user's data directory). Absolute path; optional. With it set, `GET /health` carries a `portal_cert` object, `{"state":"ok","days_left":61}`, for the certificates of the names in `portal.hosts`; without it there is no such field.

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
cert_dir = "/var/lib/caddy/.local/share/caddy/certificates"
```

The daemon reads only the public `.crt` files (`<issuer>/<name>/<name>.crt`, or the `wildcard_.<domain>` name Caddy uses for a wildcard) and never the `.key` beside them. It does not call Caddy's admin API (that has no expiry) and never touches the DNS token. The daemon's account needs read access to that folder and to nothing else of Caddy's. With several names, the worst state shows and `days_left` is the smallest.

`state` is `ok`, `warn` (fewer days than `portal.cert_warn_days`), `expired`, `missing` (no file for a name) or `unreadable`. Anything but `ok` is also a line in `flynnosd status` and a warning in the service log, at start and then hourly. Caddy renews with a third of the lifetime left, so a warning means a renewal is failing (a DNS token problem, usually).

Why: a certificate that quietly runs out takes the Portal's only door down with it, and Let's Encrypt certificates are getting shorter-lived.
