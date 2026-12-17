---
id: tick
kind: plan-op
summary: Tick or untick one box in a note; only the box changes
spec_hash: ad054afa82b18b5a
---

# tick

Ticks (or unticks) the tick box on one line of a note's body. It stands for an `update` of the note's `body` in which only that box's mark changes: `[ ]` becomes `[x]`, or back. Owner and agents. It works on Flynn's own note too, because it never touches his words (RL-18).

## What it needs

- `id`: the note, like `NT-3`.
- `line`: the line of the body that holds the box, counted from 1. Lines are split at line breaks. A box is a list line such as `- [ ] text`, `* [x] text` or `1. [ ] text`, indented or not. A box inside a fenced code block is code, not a box.
- `done`: optional. `true` (the default) ticks the box, `false` unticks it.
- `expected_version`: optional.
- `reason`: on Flynn's own note, a short reason, as for any change of something he set (KR-001). It is recorded with the tick.

## What comes back

An `update` of the note's body. The history shows the agent that ticked it.

## When it fails

- `not_found`: `id` is not a live note.
- `invalid_argument`: `line` is missing, 0, past the last line, or names a line that is not a tick box; a bad `done`; an unknown property.
- `illegal_state`: the box is already ticked (`[x]` or `[X]`), or already unticked.

On Flynn's note, rule RC-050 lets an agent's change of the body through only when every difference is a tick box's mark. A body change that flips a box and changes a word too is refused.

## Example

```json
{"op":"tick","id":"NT-3","line":2,"reason":"bought them today"}
{"op":"tick","id":"NT-3","line":3,"done":false}
```

## See also

- [note](../item-kind/note.md): the note kind and who may change what
- [update](../plan-op/update.md): the plain update a tick stands for
