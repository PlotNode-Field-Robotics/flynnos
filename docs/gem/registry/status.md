---
id: @status
kind: registry
summary: A status drawn from the ledger
spec_hash: f03e2de57c4cb3b3
---

# @status

A status drawn from the ledger itself: what was done, what was cut, what was taken back and what waits. Nobody types it, and every line names the record it came from. Read it first when you come in cold, and before you report to Flynn.

## What comes back

| Call | What it draws |
|---|---|
| `get {"ids":["@status"]}` | everything since the newest [status_update](../item-kind/status_update.md); with none yet, the newest 2000 records, and `left_out` says so |
| `get {"ids":["@status/all"]}` | everything in the ledger |
| `get {"ids":["@status/SU-1"]}` | everything since `SU-1` |
| `get {"ids":["@status/SU-1/body"]}` | `SU-1` itself: what its writer said, and its own range drawn |

A draft (the first two) has `from_m`, `to_m`, `ended` (when the last record was written), `counts`, `sections`, `since` (the update it starts after, with its title, health and judgement) and `write`: the `from_m` and `to_m` to send with the next update.

`SU-1/body` has the title, health and judgement, the `body` exactly as typed when there is one, and `drawn` when the update has both `from_m` and `to_m`. A typed body is never replaced.

## Sections

In this order, empty ones left out. Each has `key`, `title` and `rows`; a row is one item with its `lines`, and a line is `text` and `ref` (the record).

| Key | What is in it |
|---|---|
| `waiting_on_flynn` | open tickets that wait on him and open questions, since when, and how many they free |
| `scope_cuts` | checklist lines unmet at close, and lines a work order came back with unmet |
| `corrections` | reopened, voided, superseded or withdrawn, and rewritten status updates |
| `done` | tickets closed as done, with the pull request linked to them |
| `decided` | what Flynn said (marked when an agent relayed it; words he disputed are left out), and decisions settled |
| `in_progress` | tickets being worked on, who holds them, and what they wait for or that the wait is over |
| `blocked` | open tickets something else holds up |
| `dropped` | tickets closed without being done |

The range is read as of its end, so a written update draws the same way later. A section lists up to 25 rows and a row up to 6 lines; `more` counts the rest, and `counts` is always whole. When the answer would pass `max_bytes`, rows go from the last section first and `cut` says so.

## Example

```
get {"ids": ["@status"]}
get {"ids": ["@status/SU-1/body"]}
```

## See also

- [status_update](../item-kind/status_update.md): the written notes
- [@said](../registry/said.md): what Flynn said
