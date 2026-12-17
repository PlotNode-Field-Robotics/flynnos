---
id: @orientation
kind: registry
summary: How well sessions orient first, as numbers the server already has
spec_hash: d013f0dae052319d
---

# @orientation

Shows how well orientation is working: cheap counters the server already has, each for a named window. A number with nothing behind it is `null`, never 0% or 100%. It is read-only.

## What comes back

`get {"ids":["@orientation"]}` gives `enabled`, `v`, `now_ms`, `line`, `line_window`, `score`, `windows`, `open_loops`, `retractions_unacked`, `exam`, `recording_since_ms`, `gate_since_ms`, `capped`, `how` and `not_measured`. When the box has no sextant folder, `enabled` is false and the rest is left out.

- `line`: one sentence for a screen, such as `orientation 7d: orient-first 86% (6 of 7) | gate refused 2 | ack 4m (n=5) | open loops 3 open, oldest 12d | exam 4/5`. `(partial)` is added when the window is not whole.
- `score`: `line` (the newest exam and the 7-day orient-first rate, or `n/a`), `exam` and `orient_first`. It is on this registry only, so briefs cost no more.
- `windows`: the counters for `24h`, `7d` and `30d`. `how` spells out each definition.
  - `orient_first`: oriented starts over oriented plus cold. Oriented is a session started by the agent's own `brief` that made a first write. Cold is a distinct agent that wrote with no session handle at all. A read-only session counts on neither side.
  - `gate`: writes the [freshness gate](../mcp-tool/brief.md) refused and let through with a warning. `null` before `gate_since_ms`.
  - `unknown_handle_writes`, `foreign_handle_writes`, `rebriefs`, `retraction_ack` (`n`, median and longest seconds to acknowledge) and `checkpoints` (mechanical against written).
- `open_loops`: open loop records now, with the oldest and median age in days.
- `retractions_unacked`: open on sessions still in use, and the age of the oldest.
- `exam`: the newest `orient-exam` reading out of 5, or `null`.
- `partial`: a window that starts before `recording_since_ms`. `capped`: the event cap dropped older events.
- `not_measured`: what the server cannot count (the word "orient" and lie-detector hits), left out rather than guessed.

## Example

```
get {"ids": ["@orientation"]}
```

## See also

- [brief](../mcp-tool/brief.md): the call this measures
- [skill](../registry/skill.md): the procedures a session loads
- [get](../mcp-tool/get.md): how a lookup list is read
