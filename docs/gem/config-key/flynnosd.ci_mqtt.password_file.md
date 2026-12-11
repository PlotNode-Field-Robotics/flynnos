---
id: flynnosd.ci_mqtt.password_file
kind: config-key
summary: flynnosd config key `ci_mqtt.password_file`
spec_hash: 296338011e79c84c
---

# flynnosd.ci_mqtt.password_file

The path of a file that holds the broker password, and nothing else. The password itself is never written in the config (RL-51).

Example:

```toml
username = "flynnos-ci"
password_file = "/etc/flynnos/mqtt-ci-password"
```

Make the file belong to the user flynnosd runs as and readable by it alone (`chown flynnos`, `chmod 600`). flynnosd refuses to start the publisher if the file belongs to another user, if group or others have any rights on it, if it is not a plain file, if it is empty or too long, or if it is not text. The value is read once when the service starts, and it is never logged, shown by any command or put in any message.

Why: Config files get copied, committed and pasted into chats. A path is safe to share; a password is not.
