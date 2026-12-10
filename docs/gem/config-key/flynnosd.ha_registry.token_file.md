---
id: flynnosd.ha_registry.token_file
kind: config-key
summary: flynnosd config key `ha_registry.token_file`
spec_hash: 1e3764c306fdda8f
---

# flynnosd.ha_registry.token_file

The path of a file that holds an administrator's Home Assistant token, and nothing else. The token itself is never written in the config.

Example:

```toml
[ha_registry]
token_file = "/etc/flynnos/ha-registry-token"
```

Home Assistant only lets administrators list its registries, so this is not the tiles' token file. Create a long-lived token, put it in that file on ARCADE (`chown flynnos`, `chmod 600`). The file is refused if another user owns it, if group or others have rights on it, if it is not a plain file, or if it is empty, too long or has spaces. The value is sent only in the login message and never logged. FlynnOS only sends the login and three list reads.

Why: Config files get copied and pasted. A path is safe to share; a token is not. The wider rights are why this token is kept apart from the tiles' non-admin one.
