---
id: confirm_said
kind: plan-op
summary: Flynn's own tap on the Portal that a relayed answer is his
spec_hash: 46de9bf3affaa30f
---

# confirm_said

The "yes, I said that" button on a line of what agents say he said. An agent's quote starts out as only the agent's word for it (`relayed`). This tap raises that one comment to `owner_confirmed`: the words are now vouched for by Flynn himself. Only a person signed in on the Portal may send it: no agent, form, script or connector can, so an agent can never raise its own relay.

## What it needs

- `to`: the comment that keeps his words, like `cm-7`.
- `hash`: what the Portal showed, as `GET /api/v1/said` gave it. The Portal turns away a yes that has none, and a hash that no longer matches the text is refused, so a yes never covers words he did not see.

It goes to `apply` in `ops`, with no plan. To settle a day at once, send one op per line; only the two taps may share a call.

## What comes back

A receipt that names the comment and `owner_confirmed`. The words stay as they were written; [@said](../registry/said.md) now shows the line as his own.

## When it fails

- `not_permitted`: an agent or anything else that is not him on the Portal tried to vouch for a quote.
- `invalid_argument`: the text changed since it was shown (load the list again and reread it), the hash is missing, the words or the question hold a character you cannot see, `to` keeps no words of his, or the call holds another kind of op. Then no line in the call is confirmed.
- `not_supported`: sent to `plan`.

## Example

```
{"ops":[{"op":"confirm_said","to":"cm-7","hash":"<hash from the Portal>"}],"idempotency_key":"k-<new key>"}
```

## See also

- [dispute_said](../plan-op/dispute_said.md): the button for a line that is wrong
- [relay_answer](../plan-op/relay_answer.md): how the words got there
