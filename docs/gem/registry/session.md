---
id: @session
kind: registry
summary: One session's own sheet of what it wrote, holds and left running
spec_hash: d1c17dd1bbcb8dec
---

# @session

One session's sheet, read from the ledger and the session list. Read it to go on after a restart or to take over from a session that stopped, with no note from that session.

## What comes back

`get {"ids":["@session/s-1-ab12"]}`, with a session handle after the `/`. `get {"ids":["@session"]}` with your own `session` gives yours. A handle nothing is on record for is `not_found`.

| Field | Holds |
|---|---|
| `session`, `agent`, `door`, `started`, `last_call`, `model_claimed`, `order`, `parent`, `focus` | which session it is; a field with nothing to say is left out |
| `writes` | what it applied, newest first: `receipt`, `op`, `at`, `ids`, and where there is one `plan`, `claims`, `comments` |
| `claims` | `claim`, `items` and `state`: `live` (with `until`), `lapsed` (with `ran_out`, and `now_held_by` if another took it) or `ended_by_another` (with `by`, `at`). A claim it released itself has no row |
| `jobs` | its device commands: `job`, `device`, `state`, `started`, `exit`. Only for a connection that may use devices |
| `plans` | a reminder: a plan not applied is not kept over a restart, and lapses on its own, so plan again |

A list cut short has a count beside it, `writes_more`, `claims_more` or `jobs_more`. A smaller `max_bytes` cuts the lists shorter.

The sheet holds no comment text, claim note, token or command. Read a comment from its item and a command with `device` `check`.

## Example

```
get {"ids": ["@session/s-1-ab12"]}
```

## See also

- [brief](../mcp-tool/brief.md): where a session handle comes from
- [device](../mcp-tool/device.md): looks at a job
