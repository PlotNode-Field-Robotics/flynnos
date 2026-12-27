---
id: answer
kind: plan-op
summary: Record the answer of the owner to a question and let the tickets that waited go on
spec_hash: 3a215116471c94fa
---

# answer

Sets the owner's answer on a question and closes it as `answered`. It is for the owner only: the words must be the owner's, verbatim.

## What it needs

- `id`: the question.
- `expected_version`: the `v` you read (see [update](../plan-op/update.md)).
- `answer`: the owner's words, up to 8 KiB.

## What comes back

A plan row for the question, then one row for each ticket it was asked on. A ticket that waited on the owner because of the `ask` loses `waiting_on` and gets back the status it had before. A ticket that another open question still blocks stays waiting, and one the owner set to wait by hand is not touched. These knock-on changes happen even if someone claimed the ticket.

## When it fails

- `not_permitted`: the caller is not the owner. An agent should `comment` on the question instead. The owner on the Portal answers through a passkey step-up, which takes only a question that is still open or asked, at the version that was shown, with an answer that is not blank: one of its `choices` or the owner's own words, signed exactly as sent.
- `invalid_argument`: the item is not a question, or the answer does not fit the field.
- `illegal_state`: the question is already closed.
- `conflict`, `version_required`, `not_found`: as for `update`.

## Example

```
{"op":"answer","id":"FT-40","expected_version":"v:2","answer":"5 m, as you suggest"}
```

## See also

- [ask](../plan-op/ask.md): put the question
- [question](../item-kind/question.md): its fields and statuses
