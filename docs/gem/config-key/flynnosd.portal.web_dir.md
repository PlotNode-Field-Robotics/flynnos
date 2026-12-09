---
id: flynnosd.portal.web_dir
kind: config-key
summary: flynnosd config key `portal.web_dir`
spec_hash: 6afef7605729d782
---

# flynnosd.portal.web_dir

`[portal] web_dir` is the folder of the web build now in use (the updater's `current` link, for example `/srv/flynnos-portal/current`). The daemon reads `build.json` in it and reports the build id from `GET /api/v1/build`, so an old cached copy of the app can say "update ready". Absolute path; optional.

```toml
[portal]
listen = "127.0.0.1:8791"
web_dir = "/srv/flynnos-portal/current"
```

Why: the web files and the daemon are one release, and this is how the app notices it is behind.
