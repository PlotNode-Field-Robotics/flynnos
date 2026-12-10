# Capture: reference

Rests on: RL-17, RL-18, RL-19, RL-23, RL-25, RL-49, RL-51, RL-86; kinds as `get @kinds` lists them.

## Fields that matter

- **decision**: `title`, `status`, `question`, `words`, `words_label` (`owner`, `owner_confirmed`, `relayed`), `reading`, `options`, `outcome`, `decided_at`. Words always come with a label.
- **open_loop**: `text` (at most 300 characters), `owes` (`owner`, `agent:<name>`, or a note), `item`, `due`, `state` (`open`, `closed`, `handed_back`). Close with `{"op":"close_loop","id":"OL-3","note":"..."}`, saying how it ended.
- **checkpoint**: `summary` (one line), `done`, `decided`, `next`, `blocked`, `loops`, `project`, `session`. Written once, never edited.
- **idea**: `subject`; statuses new, exploring, parked, promoted, dropped. Close with resolution `done` (it becomes promoted) or `dropped`.
- **ticket** (RL-25): a category (a code from `get @categories`), at least two tags, a priority, a parent epic, and a body that says why.

## Examples

- `apply {"ops":[{"op":"capture","subject":"Shed light on a timer"}],"idempotency_key":"k-cap-7a1e","session":"<session>"}`
- `{"op":"create","kind":"open_loop","fields":{"text":"Check Pump A after the storm","owes":"owner"}}`
- Friction: `{"op":"capture","subject":"find: cannot filter by closed date","kind":"task","tags":["mcp-friction"],"parent":"FT-336"}` (one line, no story).

## What not to capture

Secrets (RL-51), private data that would reach GitHub (RL-49), and your own reasoning transcripts. A capture is what a later session needs to carry on, not a log of what you thought.
