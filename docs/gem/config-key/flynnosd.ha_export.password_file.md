---
id: flynnosd.ha_export.password_file
kind: config-key
summary: flynnosd config key `ha_export.password_file`
spec_hash: 8b40154403aab4ce
---

# flynnosd.ha_export.password_file

The path of a file that holds the broker password, and nothing else. The password itself is never written in the config.

Example:

```toml
username = "flynnos"
password_file = "/etc/flynnos/mqtt-password"
```

Make the file belong to the user flynnosd runs as and readable by it alone (`chown flynnos`, `chmod 600`). flynnosd refuses to start the publisher if the file belongs to another user, if group or others have any rights on it, if it is not a plain file, if it is empty or too long, or if it is not text. The value is read once when the service starts, and it is never logged or shown by any command.

Why: Config files get copied, committed and pasted into chats. A path is safe to share; a password is not. `flynnos.toml` refuses any password value written inline.
