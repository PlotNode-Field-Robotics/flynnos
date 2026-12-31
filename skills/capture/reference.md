# Capture: reference

Rests on: RL-17, RL-18, RL-19, RL-23, RL-25, RL-49, RL-51, RL-93, RL-96; kinds as `get @kinds` lists them.

## Fields that matter

- **decision**: `title`, `status`, `question`, `words`, `words_label` (`owner`, `owner_confirmed`, `relayed`), `reading`, `options`, `outcome`, `decided_at`. Words always come with a label.
- **open_loop**: do not open new ones (RL-93). Close an old one with `{"op":"close_loop","id":"OL-3","note":"..."}`, saying how it ended.
- **handoff** (work order): see the `checkpoint-and-handoff` procedure. Do not create checkpoints (RL-93).
- **idea**: `subject`; statuses new, exploring, parked, promoted, dropped. Close with resolution `done` (it becomes promoted) or `dropped`.
- **ticket** (RL-25): a category (a code from `get @categories`), at least two tags, a priority, a parent epic, and a body that says why.

## Examples

- `apply {"ops":[{"op":"capture","subject":"Shed light on a timer"}],"idempotency_key":"k-cap-7a1e","session":"<session>"}`
- A later: `{"op":"capture","subject":"Check Pump A after the storm","kind":"task"}`, with the ticket fields above.
- MCP problem, on the standing ticket for `find` (the id is made up): `{"op":"comment","id":"FT-12","body":"Did: filtered by closed date. Happened: refused. Fix: accept a date there."}`

## What not to capture

Secrets (RL-51), private data that would reach GitHub (RL-49), and your own reasoning transcripts. A capture is what a later session needs to carry on, not a log of what you thought.
