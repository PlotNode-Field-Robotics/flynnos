---
id: confirm_said
kind: plan-op
summary: Flynn's own tap on the Portal that a relayed answer is his
spec_hash: 46de9bf3affaa30f
---

# confirm_said

The "yes, I said that" button on a line of what agents say he said. It labels one comment `owner_confirmed`. Only a person signed in on the Portal may send it: no agent, form, script or connector can, so an agent can never raise its own relay.

## What it needs

- `to`: the comment that keeps his words, like `cm-7`.
- `hash`: what the Portal showed, as `GET /api/v1/said` gave it. A tap whose hash does not match the text is refused. The Portal refuses a yes without one.

Send it to `apply` in `ops`, with no plan. Several `confirm_said` and `dispute_said` may go in one call, to settle a day at once; no other op may ride along.

## What comes back

A receipt that names the comment and the label. The comment is not edited; [@said](../registry/said.md) shows the label given last.

## When it fails

- `not_permitted`: the caller is not a person on the Portal.
- `invalid_argument`: `to` is not a comment that keeps his words, an unknown key, or another kind of op in the call. Nothing in the call is written.
- `not_supported`: sent to `plan`.

## Example

```
{"ops":[{"op":"confirm_said","to":"cm-7"}],"idempotency_key":"k-<new key>"}
```

## See also

- [dispute_said](../plan-op/dispute_said.md): the other tap
- [relay_answer](../plan-op/relay_answer.md): how the words got there
