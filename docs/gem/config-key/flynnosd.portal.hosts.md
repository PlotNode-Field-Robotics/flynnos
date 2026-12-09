---
id: flynnosd.portal.hosts
kind: config-key
summary: flynnosd config key `portal.hosts`
spec_hash: feb89c970831af0e
---

# flynnosd.portal.hosts

`[portal] hosts` lists the public host names the Portal listener answers to. A request whose `Host` header is not on the list, or is not `localhost`, `127.0.0.1` or `[::1]`, is refused with 421 before anything else happens. That is the guard against a web page on another site reaching the listener through your own browser (DNS rebinding). Names only: no port, scheme or path; up to 8; default empty (loopback names only).

```toml
[portal]
listen = "127.0.0.1:8791"
hosts = ["portal.example"]
```

Caddy must pass the browser's `Host` through unchanged, which `reverse_proxy` does by default: do not add `header_up Host`. `X-Forwarded-Host` is never read.

The same guard makes any request that can change something (not GET, HEAD or OPTIONS) come from a page on an allowed host: `Sec-Fetch-Site` must be `same-origin` and `Origin`, when sent, must be exactly `https://<an allowed name>` (no other port) or `http://<a loopback name>:<the listen port>`. Otherwise it is refused with 403.

Why: the daemon's door is on loopback, and the only name it should answer to is the Portal's own.
