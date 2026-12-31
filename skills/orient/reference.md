# Orient: reference

Rests on: wake-1 (CLAUDE.md), F-060.1, F-060.2, F-060.3, F-061.1, RL-15, RL-28, RL-52.

## What the brief holds

- A fixed block first (version, home zone, model, rules, goal), so the start is the same from call to call (F-060.3). Rules are sent in full on a call without `since`, on the first call of a session, and when `rules_v` changes; otherwise only the safety rules plus `rules_note`.
- Then the marker, your session, changes since your last brief, claims held by other sessions, blocked and in-progress work, open retractions, hand-offs, suggested next work, and an anchor card at the end.
- Every tool result ends with a short drift footer (head marker, your cursor, open retractions, `safe:`). `call brief` or `gate:` in it means orient again.

## Reconciliation wording

One line per retraction, in this shape, then acknowledge:

> "r:12:FT-3: I believed FT-3 was open and unclaimed; it is now closed by PR 7. Acknowledging."

Never acknowledge a retraction you did not read. A safety-class retraction blocks writes to its items until acknowledged.

## Fallback ladder

DRAFT: Flynn to check this ladder. It is a suggested order, not a rule in the repo; rung 3 uses real resources but the ordering is the drafter's own.

Stop at the first rung that works; say which rung you are on.

1. `brief` through the local FlynnOS tools.
2. `brief` through the remote connector (the second door; its big changes start restricted, F-061.2).
3. `brief` is down but a resource read works: `flynn://orientation/card` (goal, cursor, top rules, current checkpoint, safe or not) and `flynn://rules/current`. This is a partial orient: say "partial" and write nothing that needs the full picture.
4. Nothing reachable: one line to Flynn saying FlynnOS is unreachable; read files and think only; keep a list of what you could not record (decisions heard, loops, work-order returns, claim releases and their waits) and write it back when the door opens.

If a procedure itself cannot be loaded as a skill, read it with `get {"ids":["@skill/<name>"]}` (the read-procedure fallback, F-061.1).

If you suspect the door itself is broken (not just FlynnOS being down), see the `bridge-doctor` procedure.
