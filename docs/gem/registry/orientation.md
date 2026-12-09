---
id: @orientation
kind: registry
summary: `get` registry @orientation
spec_hash: d013f0dae052319d
---

# @orientation

`get {"ids":["@orientation"]}` shows how well orientation is working, as cheap numbers the server already has. It is read-only, and every number says which window it covers. A number with nothing behind it is `null`, never 0% or 100%.

`score.line` is the one line for a screen (the Portal): the newest exam reading with its date and the 7-day orient-first rate, for example `orient exam 4/5 (2026-12-09) | orient-first 7d 86% (6 of 7)`. It says `n/a` where there is nothing to show (`orient exam n/a (never run)`, `orient-first 7d n/a`) and adds `partial` when the 7-day window is not whole; it never shows a number that is not there. `score.exam` and `score.orient_first` carry the same values as fields. It is a field of this registry only; `brief` does not carry it, so agent briefs cost no more.

`line` is one compact sentence for a screen or a brief, for example `orientation 7d: orient-first 86% (6 of 7) | gate refused 2 | ack 4m (n=5) | open loops 3 open, oldest 12d | mechanical checkpoints 40% (2 of 5) | exam 4/5`. `windows` holds the same counters for `24h`, `7d` and `30d`; `how` spells out each definition in the answer itself.

The counters:

- `orient_first`: oriented / (oriented + cold), both counted as distinct starts in the window. Oriented is a session the agent's own `brief` started that made its first write (plan, apply, comment, claim) in the window. Cold is a distinct agent that sent at least one write with no session handle at all, however many such writes (`cold_writes` is the raw count); in warn mode an agent writing cold ten times is one cold start. A session that only reads is counted on neither side (`read_only_starts`). A session started by a gate refusal's briefing is `refusal_sessions`, not oriented. One agent name is one cold unit per window, however many sessions it runs.
- `gate`: how many writes the freshness gate refused and how many it let through with a warning. `null` for a window that starts before `gate_since_ms`, the day gate recording began, because the older days were never recorded.
- `unknown_handle_writes`, `foreign_handle_writes`: writes sent with a handle the server does not know, or another agent's handle. Not part of `orient_first`.
- `rebriefs`: briefs on a session that had already been briefed, for any reason. This is not a count of Flynn typing "orient": the server never sees that word.
- `retraction_ack`: for safety and behavioural retractions acknowledged in the window, how many (`n`) and the median and longest time (seconds) from delivery to acknowledgement. `retractions_unacked` is how many are open right now on sessions still in use (last call under 24 hours) and how old the oldest is; `ended_sessions_n` counts the open ones on ended sessions separately, since nobody can acknowledge those any more.
- `checkpoints`: checkpoint records created in the window, `mechanical` (written by the quiet-session sweep) against `written` (everything else), and `mechanical_share`.
- `open_loops`: open loop records now, with the oldest and median age in days.
- `exam`: the newest reading of the `orient-exam` meter (the cold-start exam, out of 5), or `null` if none was ever recorded.

`partial` is `true` on a window that starts before `recording_since_ms` (the oldest line the sextant holds): its orient-first, gate, rebrief and acknowledgement numbers cover only part of the window, and the compact line says `(partial)`. `capped` is `true` when the in-memory event cap dropped older events. Checkpoints, open loops and the exam come from the chain and are never partial.

`not_measured` lists what the server cannot count and why: the orient word, and lie-detector hits. They are left out rather than guessed.

Why: the point of orientation work is to prove it works. These numbers move when agents stop orienting first, when retractions sit unread, when sessions end without a written checkpoint, and when loops go stale. History reaches back only as far as the sextant keeps its day files. Lines written before this was switched on cannot say which sessions a refusal started, so they count as oriented, and a session's first write is logged exactly only from this version on.
