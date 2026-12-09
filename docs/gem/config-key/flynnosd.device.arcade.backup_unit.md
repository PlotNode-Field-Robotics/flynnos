---
id: flynnosd.device[].arcade.backup_unit
kind: config-key
summary: flynnosd config key `device[].arcade.backup_unit`
spec_hash: 3f4cf4ebe259f884
---

# flynnosd.device[].arcade.backup_unit

`[device.arcade] backup_unit` is the systemd unit `arcade.backup.now` starts. It is the nightly backup job (docs/design/backups.md): it stops flynnosd for a few seconds, exports and verifies the ledger, and starts flynnosd again.

```toml
backup_unit = "sea-backup.service"
```

A `.service` unit only, default `sea-backup.service`. The op takes no arguments, so this setting is the only thing that decides what runs. flynnosd's user needs a polkit rule that lets it start exactly this unit; without it the op fails with `not_permitted` and says so.
