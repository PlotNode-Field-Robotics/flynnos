---
id: flynnosd.sextant.portal_origin
kind: config-key
summary: flynnosd config key `sextant.portal_origin`
spec_hash: ae8066d28c355475
---

# flynnosd.sextant.portal_origin

`[sextant] portal_origin` is the origin the MCP Apps cockpit card links to, for example `https://portal.example`. It must be `https://host[:port]` (or `http://` on loopback) with a real host and no path, query or credentials; a trailing `/` is removed. Absent (the default) means the cockpit shows no Portal links. The port, when given, is 1 to 65535. A running hub reads it once at start, so after `flynnos apply` it takes the new value at its next restart.

```toml
[sextant]
portal_origin = "https://portal.example"
```

The service writes it into the settings file the MCP hub reads (`brief.json`), so every client of the shared hub sees the same links. The hub no longer reads the old `FLYNNOS_PORTAL_ORIGIN` environment variable: one client's environment cannot set what other clients see. The origin is escaped when it is put in the page.
