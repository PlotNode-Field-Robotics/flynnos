---
id: @logs
kind: registry
summary: Counts of the log feed, per source and level
spec_hash: 50700048a191fcea
---

# @logs

A summary of the log feed (I/O TOWER): how many lines each source wrote at each level, what is waiting for acknowledgement, and the cursor to follow the feed from. It reads counts only; the lines themselves come from `find` with `view: logs`.

## What comes back

`get {"ids":["@logs"]}` gives:

- `feed`: the feed's name.
- `cursor`: the position to follow from: send it as `filter.since` in a logs `find`.
- `floor`: the lowest level kept (`trace`, `debug`, `info`, `warn` or `error`).
- `retained`: how many entries are in memory now.
- `unacked`: pinned entries nobody has acknowledged.
- `lines`: lines kept, by level.
- `dropped`: lines the rate limits dropped. `evicted`: entries that left the memory ring. `pins_lost`: unacknowledged pins lost past the pin capacity.
- `sources`: one row per source with `source`, `lines`, `dropped`, `below_floor`, `unacked` and `last_t`.

Each line has a short `message` (one line, at most 100 characters; quoted values blanked as `"..."`) so a refused call or a failed query in a batch says what went wrong. Messages and fields were masked when they entered the feed; secrets do not leave.

## Example

```
get {"ids": ["@logs"]}
find {"queries": [{"view": "logs", "filter": {"source": "arcade.power", "level": "warn"}, "limit": 20}]}
```

## See also

- [find](../mcp-tool/find.md): `view: logs` reads the lines
- [health](../registry/health.md): the "Up" list
- [system](../registry/system.md): the box's own readings
