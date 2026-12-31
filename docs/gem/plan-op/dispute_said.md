---
id: dispute_said
kind: plan-op
summary: Flynn's own tap on the Portal that a relayed answer is wrong
spec_hash: e9573a961ddb9fec
---

# dispute_said

The "wrong" button: Flynn's way to say that a quote or an answer put in his mouth is not his. The line is marked `disputed`, and from then on it must not be acted on: status drawings no longer list those words as something he decided. An agent cannot send this, so it cannot quietly throw out an answer it dislikes; only a person signed in on the Portal can.

## What it needs

- `to`: the comment with the wrong words, like `cm-7`.
- `hash`: optional here, unlike a yes. A no is safe to take even without it. When one is sent and the text has changed since, the tap is refused.

Call `apply` directly with it in `ops`. Rejections and yeses from the same sitting can travel together; nothing else can.

## What comes back

A receipt naming the comment as `disputed`. Nothing is deleted: the wrong quote stays on the ticket for the record, labelled so that readers of [@said](../registry/said.md) can see he rejected it. The newest tap wins, so a later yes can undo a mistaken no.

## When it fails

- `not_permitted`: only he can reject a quote, and only on the Portal. An agent that thinks it quoted him wrongly should tell him, not tap.
- `invalid_argument`: nothing of his is kept under `to`, a key other than `op`, `to` and `hash` was sent, or an unrelated op was mixed in. The whole call is then dropped.
- `not_supported`: `plan` cannot preview a tap.

## Example

```
{"ops":[{"op":"dispute_said","to":"cm-7"}],"idempotency_key":"k-<new key>"}
```

## See also

- [confirm_said](../plan-op/confirm_said.md): the button for a line that is right
- [relay_answer](../plan-op/relay_answer.md): where a disputed answer came from
