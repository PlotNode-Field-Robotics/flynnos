---
id: flynnosd.portal.listen
kind: config-key
summary: flynnosd config key `portal.listen`
spec_hash: a32ca89c408c3d75
---

# flynnosd.portal.listen

`[portal] listen` turns on the Portal's API listener and says where it listens: a loopback address like `127.0.0.1:8791`. With no `[portal]` section, nothing listens. A non-loopback address is refused when the config is read, so the listener can never be reached from the network without the reverse proxy (Caddy) in front.

```toml
[portal]
listen = "127.0.0.1:8791"
```

Until sign-in exists, every `/api/v1` route except `health` and `build`, and the `/events` stream, answers 401.

Why: the Portal always requires sign-in, on the home network too, so the daemon's own door stays on loopback and Caddy is the one door out.
