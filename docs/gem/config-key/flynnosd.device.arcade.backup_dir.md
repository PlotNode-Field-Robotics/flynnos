---
id: flynnosd.device[].arcade.backup_dir
kind: config-key
summary: flynnosd config key `device[].arcade.backup_dir`
spec_hash: d0e6992a1b1f3bf0
---

# flynnosd.device[].arcade.backup_dir

`[device.arcade] backup_dir` is where the nightly backups land. `arcade.backup.now` shows the newest `sea-YYYY-MM-DD.flynnosx` file there in its plan preview, so you can see what the last good backup is before starting a new one.

```toml
backup_dir = "/var/backups/flynnos"
```

An absolute path, default `/var/backups/flynnos` (the same place the System panel reads).
