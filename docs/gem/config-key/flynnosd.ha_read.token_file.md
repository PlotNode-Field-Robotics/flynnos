---
id: flynnosd.ha_read.token_file
kind: config-key
summary: flynnosd config key `ha_read.token_file`
spec_hash: 778767301e05d81d
---

# flynnosd.ha_read.token_file

The path of a file that holds the Home Assistant token, and nothing else. The token itself is never written in the config.

Example:

```toml
[ha_read]
token_file = "/etc/flynnos/ha-read-token"
```

Make a dedicated non-admin Home Assistant user, create a long-lived token for it, and put the token in that file on ARCADE (`chown flynnos`, `chmod 600`). flynnosd refuses to start the reader if the file belongs to another user, if group or others have any rights on it, if it is not a plain file (a symlink is refused too), if it is empty, too long or not text, or if it holds spaces or more than one line. The value is read once when the service starts, sent only in the login message to Home Assistant, and never logged or shown by any command.

Why: Config files get copied, committed and pasted into chats. A path is safe to share; a token is not. A non-admin user means a FlynnOS fault cannot hand over Home Assistant admin.
