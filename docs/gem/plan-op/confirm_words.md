---
id: confirm_words
kind: plan-op
summary: Ask the client whether relayed words are really from the owner, and label them if it says yes
spec_hash: 761a876a6470c0a0
---

# confirm_words

Shows the caller's client a yes or no form, "is this what you said?", for the words of a decision that an agent relayed. If the client returns yes, the decision's `words_label` changes from `relayed` to `relayed_form_yes`.

That label means only that the client said yes. It is not signed and is not proof from the owner, so every owner-only action stays closed. Rule RC-015 refuses the label from any other writer.

## What it needs

- `id`: a `decision` whose `words_label` is `relayed`, like `F-58`.

The op goes alone: one op in its own `apply` call, with an `idempotency_key`, and no key but `op` and `id`. It cannot go in `plan`. The client must support forms (MCP elicitation).

## What comes back

On yes: the usual apply result, plus `mws.form` with `result` `client_returned_yes` and the label. On anything else nothing is written and the result says `not_applied` with the reason in `mws.form.result`: `declined`, `cancelled`, `not_his_words` (the client said no), `unavailable`, or `already_confirmed` when the label is already `relayed_form_yes`, `owner` or `owner_confirmed`. The form waits up to 5 minutes. A retry under the same key returns the stored result.

## When it fails

- `invalid_argument`: more than one op, a key other than `op` and `id`, a bad id, or an answer that did not fit the form.
- `not_found`: no such live item.
- `illegal_state`: the item is not a decision with words, or its words are not labelled `relayed`.
- `not_supported`: the client declared no form support. Nothing is written. The refusal gives a plan that asks Flynn with a `question` instead.

## Example

```
{"ops":[{"op":"confirm_words","id":"F-58"}],"idempotency_key":"k-cw-0001"}
```

## See also

- [decision](../item-kind/decision.md): its `words` and `words_label`
- [apply](../mcp-tool/apply.md): the tool that takes it
- [ask](../plan-op/ask.md): the other way to check with Flynn
