---
id: @orientation
kind: registry
summary: `get` registry @orientation
spec_hash: d013f0dae052319d
---

# @orientation

`get {"ids":["@orientation"]}` shows how well orientation is working, as cheap numbers the server already has. It is read-only, and every number says which window it covers. A number with nothing behind it is `null`, never 0% or 100%.

`line` is one compact sentence for a screen or a brief, for example `orientation 7d: orient-first 86% (6 of 7) | gate refused 2 | ack 4m (n=5) | open loops 3 open, oldest 12d | mechanical checkpoints 40% (2 of 5) | exam 4/5`. `windows` holds the same counters for `24h`, `7d` and `30d`; `how` spells out each definition in the answer itself.

The counters:

- `orient_first`: oriented / (oriented + unoriented). Oriented is a session the agent's own `brief` started. Unoriented is a write (plan, apply, comment, claim) that arrived with no session handle at all. A session started by a gate refusal's briefing is counted separately as `refusal_sessions`, not as oriented.
- `gate`: how many writes the freshness gate refused and how many it let through with a warning.
- `unknown_handle_writes`, `foreign_handle_writes`: writes sent with a handle the server does not know, or another agent's handle. Not part of `orient_first`.
- `rebriefs`: briefs on a session that had already been briefed, for any reason. This is not a count of Flynn typing "orient": the server never sees that word.
- `retraction_ack`: for safety and behavioural retractions acknowledged in the window, how many (`n`) and the median and longest time (seconds) from delivery to acknowledgement. `retractions_unacked` is how many are open right now and how old the oldest is.
- `checkpoints`: checkpoint records created in the window, `mechanical` (written by the quiet-session sweep) against `written` (everything else), and `mechanical_share`.
- `open_loops`: open loop records now, with the oldest and median age in days.
- `exam`: the newest reading of the `orient_exam` meter (the cold-start exam, out of 5), or `null` if none was ever recorded.

`not_measured` lists what the server cannot count and why: the orient word, and lie-detector hits. They are left out rather than guessed.

Why: the point of orientation work is to prove it works. These numbers move when agents stop orienting first, when retractions sit unread, when sessions end without a written checkpoint, and when loops go stale. History reaches back only as far as the sextant keeps its day files (`recording_since_ms`); gate verdicts are counted from the day this was first switched on, and older session lines cannot say which sessions a refusal started, so they count as oriented.
