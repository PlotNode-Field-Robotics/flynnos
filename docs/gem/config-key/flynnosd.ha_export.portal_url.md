---
id: flynnosd.ha_export.portal_url
kind: config-key
summary: flynnosd config key `ha_export.portal_url`
spec_hash: 376da4101c343f7a
---

# flynnosd.ha_export.portal_url

The Portal's web address, so the FlynnOS device page in Home Assistant gets a **Visit** link that opens it. Optional. Leave it out and the device page simply has no link.

Examples:

```toml
[ha_export]
portal_url = "https://portal.example.test/"
```

```toml
portal_url = "https://portal.example.test:8443/home"
```

The rule is strict: `https` only, a plain host name (and optional port), and nothing after a `?` or a `#`. A login in the address (`https://user:pw@...`) is refused too. Anyone who can open the device page in Home Assistant can see this link, so nothing secret may ride in it. A value that breaks the rule stops flynnosd from starting, with a message naming this key.

This sets the link on the one existing device, **ARCADE FlynnOS**, which carries the summary sensors (Needs you, Due today, Overdue, Next due, Backup age) along with the rest of the status. It is not a second device. The link is part of the retained discovery config, so Home Assistant picks up a change after the next restart of flynnosd. Changing it needs that restart anyway.

Why: The device page is where you land when a sensor looks wrong, and the Portal is where you fix it. One tap beats typing the address on a phone.
