---
id: ask_round
kind: plan-op
summary: Register the questions you are about to put to Flynn, and get back the text to show him
spec_hash: 2c86bce06ca4d751
---

# ask_round

Send this before you ask him a round in chat. The server writes the questions as one comment on a ticket and answers with that same text, so what he is shown and what is recorded are the same words. A round too long for one comment is cut there, with the call that reads it all (`get @said/whole/<ticket>`); he is still shown, and the record keeps, every word. When he answers, [relay_answer](../plan-op/relay_answer.md) with `to` needs only his picks and words. It is for agents.

## What it needs

- `about`: a list of 1 to 20 ids of the tickets that wait on the answer. The comment goes on the first.
- `weight`: `small`, or `design` when a choice changes how FlynnOS is built. Each answer of a `design` round also writes a decision record.
- `qs`: 1 to 8 questions, each with `n`, `q`, `rec`, and optionally `choices`, `why`, `gate` and `pos`, as in [relay_answer](../plan-op/relay_answer.md).

Send it to `apply` in `ops`, or in `plan` beside other ops.

## What comes back

The comment's id (`cm-7`), which is the round's id, and in `warnings` one entry with code `show_him` whose `message` is the text to show him. A retry answers without the warning; read the comment, or `get @said/whole/<ticket>` when it is cut.

`form: true` is written but switched off, so it answers `not_supported`. Switched on, it would show him a round of at most 4 questions as a form (only to a session client), and relay his picks labelled `relayed_form_yes`, with no words.

## When it fails

- `invalid_argument`: a question that does not hold together (see [relay_answer](../plan-op/relay_answer.md)), a missing or unknown `weight`, or `about` empty, over 20 or naming a ticket twice.
- `not_found`: a ticket in `about` is not there.
- `not_permitted`: the caller is not an agent.
- `not_supported`: `form: true`.

## Example

```
{"ops":[{"op":"ask_round","about":["FT-12"],"weight":"small",
  "qs":[{"n":1,"q":"Keep the old shed light?","rec":"yes","why":"it still works","gate":"config_change"}]}],
 "idempotency_key":"k-<new key>"}
```

## See also

- [relay_answer](../plan-op/relay_answer.md): records what he answered
- [@said](../registry/said.md): everything kept of what he said
