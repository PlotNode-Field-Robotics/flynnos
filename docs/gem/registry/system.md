---
id: @system
kind: registry
summary: Health of the box FlynnOS runs on: CPU, memory, disk, power, backup
spec_hash: f696300a8ea0beb1
---

# @system

A health check of the box FlynnOS runs on: CPU, memory, disk, temperature, power, uptime, network links, failed services and clock sync, plus whether its backup and updates are current and how close the FlynnOS service is to its own limits. It is read-only and cheap: it returns the last reading, so asking often costs nothing.

## What comes back

`get {"ids":["@system"]}` gives these readings. Each is `null` until first collected or where the platform cannot give it. `null` means not known, never zero.

| field | meaning |
|---|---|
| `cpu`, `memory`, `disk`, `temp`, `power`, `uptime_s`, `os`, `net`, `failed_units`, `clock` | the plain readings. `failed_units` has `count` and `names`; `clock` has `synced`. |
| `top_processes` | the busiest processes, `by_cpu` and `by_mem`, with their short command names only, and `total` seen. `cpu_pct` is a share of one core since the last reading, so `by_cpu` is empty until the second one. |
| `updates` | `{pending}`: packages the OS could upgrade, from a dry run. `null` where there is no package manager. |
| `backup` | the newest backup file named `sea-YYYY-MM-DD.flynnosx` in `/var/backups/flynnos`: its `date` and `modified_ms`. Only names and times are read. `date: null` means the folder is empty; `backup: null` means there is no such folder here. |
| `service_limits` | the FlynnOS service's own use against its limits, on Linux. `tasks` has `current`, `max`, `pct`; `memory` has `current_bytes`, `inactive_file_bytes` (reclaimable file cache), `high_bytes`, `max_bytes`, `pct` (of `max_bytes`, else of `high_bytes`). A limit reads `"max"` when none is set. `current_bytes` and `pct` include file cache; the warning line leaves `inactive_file_bytes` out. `null` when not read (also listed in `not_collected`). Where the machine has no memory controller, `current_bytes` is the process's own resident memory (`current_from` says so), `enforced` is `false` and `note` says `limit not enforced on this machine`: a limit written in the service file does nothing there. Once the service has trimmed its memory, `memory.last_trim` has `at_ms`, `before_bytes` and `after_bytes` (resident memory), `anon_before_bytes`, `anon_after_bytes` and `ms` (how long the trim took); see [flynnosd](../settings/flynnosd.md). At 80% or more, `brief` (when served by flynnosd) says so in `health.why` and Portal Home shows the line. |
| `memory_breakdown` | where the memory of the process that answers goes (`collector` says which process). Only when `fields` names it. See below. |
| `devices` | `{configured}`: how many devices are configured. It does not contact them. `null` without the `devices:read` scope. |
| `up` | the same list as [health](../registry/health.md). `null` without the scope or when no checker runs. |
| `ledger` | `seq` and `head`, the chain head in full. |
| `blobs` | the file store against its quota: `used_bytes` (the files recorded in the ledger), `limit_bytes` and `pct`. Nothing is removed from the store yet, so `used_bytes` only grows. `null` when the server has no blob store. |
| `knowledge` | `{built: false}`. |
| `collector`, `source`, `at_ms`, `collected_ms`, `not_collected` | where the readings came from and when. |

## Where the memory goes

`memory_breakdown` works on a machine with or without a memory limit. Think of a moving day: how much the van weighs, how much of that is empty boxes, and what is in the labelled boxes.

| part | meaning |
|---|---|
| `process` | from the operating system: `resident_bytes`, `peak_resident_bytes`, `anon_bytes` (made while running), `file_bytes` (the program and mapped files), `shmem_bytes`, `swap_bytes`, `proportional_bytes`, `private_dirty_bytes`, `threads`. `null` off Linux. |
| `allocator` | from the C library: `arena_bytes` taken from the system, `in_use_bytes`, `free_kept_bytes` (freed but not given back) and `mapped_bytes` (large blocks of their own). `null` with another C library. |
| `holders` | the big things: `ledger_records`, `journal_entries`, `device_actions`, `items` (current fields), `item_history_entries`, `comments`, `articles` (a part of `items` and their history), `idempotency_keys`, `other_view` (links, claims and the like). `count`; `bytes`, the size of the text kept; `heap_bytes`, an estimate of the memory that holds it, which is larger. |
| `accounted_heap_bytes` | every `heap_bytes` added up (`articles` once), and the search index's text. |
| `unexplained_bytes` | resident memory less `accounted_heap_bytes`: the program itself, stacks, memory the allocator keeps, and whatever nothing above counts. |
| `holders_age_s` | how old that count is. It is taken again at most every 5 minutes. |
| `scrubber` | `cache_sets`: how many sets of the secret scrubber's working memory have been made. |
| `search_index` | `copies` built now, their `passages` and `heap_bytes` (the index keeps no text of its own). |
| `kora_files` | how many files Kora keeps and their size on disk. |

`view: full` or `view: history` adds `history`: the sparkline samples of `cpu_pct`, `memory_pct` and `temp_c`, with their window. `fields` keeps only the named top-level keys.

## Example

```
get {"ids": ["@system"]}
get {"ids": ["@system"], "view": "full"}
get {"ids": ["@system"], "fields": ["updates", "backup", "top_processes"]}
```

## See also

- [health](../registry/health.md): the "Up" list
- [devices](../registry/devices.md): the configured devices
- [get](../mcp-tool/get.md): `view` and `fields`
