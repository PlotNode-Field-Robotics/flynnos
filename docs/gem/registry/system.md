---
id: @system
kind: registry
summary: `get` registry @system
spec_hash: 83ba7678b597f1ac
---

# @system

`get @system` is a health check of the box FlynnOS runs on (ARCADE): CPU, memory, disk, temperature, power, uptime, network links, failed services and clock sync, plus the things you look at before trusting the box. It is the data behind the SYSTEM panel of the main view. It is read-only and cheap: it returns the last reading RECOGNIZER took, so asking often costs nothing.

```
get {"ids": ["@system"]}
get {"ids": ["@system"], "view": "full"}          # adds the sparkline history
get {"ids": ["@system"], "fields": ["updates", "backup", "top_processes"]}
```

What each reading means:

| field | meaning |
|---|---|
| `top_processes` | the busiest processes: `by_cpu` and `by_mem`, five each, and `total` seen. A process is its short command name only (never its command line or path). `cpu_pct` is a share of one core since the last reading (100 is one full core); `by_cpu` is empty until the second reading. |
| `updates` | `{pending}`: how many packages the OS could upgrade, from a dry run that changes nothing. `null` when the box has no package manager here (a Mac). Refreshed hourly. |
| `backup` | the newest Sea backup, `sea-YYYY-MM-DD.flynnosx` in `/var/backups/flynnos`: `date` from its name and `modified_ms` from the file's time. Only names and times are read, never the file. `date: null` means the folder exists and holds no backup; `backup: null` means there is no such folder on this box. |
| `devices` | `{configured}`: how many devices the device hub manages (see `@devices`). It counts configuration; it does not contact a device, so it cannot say online or offline. `null` for a caller without the `devices:read` scope. |
| `knowledge` | `{built: false}` until the Knowledge Store exists. |
| `not_collected` | readings that are missing on purpose (`plugins`). |

Every reading is `null` until first collected or where the platform cannot give it. A `null` means "not known", never "zero".

Why: one cheap read answers "is the box healthy and is its safety net current", without a shell on the box. The backup and update readings use fixed read-only commands and paths; nothing here can write.
