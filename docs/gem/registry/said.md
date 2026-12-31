---
id: @said
kind: registry
summary: What Flynn said, with the question and recommendation where they were recorded
spec_hash: a86d8768588b9d98
---

# @said

The comments that keep his own words, newest first. Read it to find what he answered without searching ticket by ticket.

## What comes back

`get {"ids":["@said"]}` gives `count` (all of them), `shown` and `said`, a list of rows. Each row has `comment`, `item` (the ticket), `label` (`relayed`: an agent typed it; `owner_confirmed` or `disputed`: he said so on the Portal; `relayed_form_yes`: he picked it in a form), `said_at` (his home clock), `words`, `recorded` (when it was written), `by` (the agent) and `session`. A row shows at most 200 characters of each `q`, and at most 400 of `words` (only a plain comment's quote can be longer); a cut text ends in `[cut]` and the row has `cut`: true and `whole`, the call that returns it all. `get {"ids":["@said/whole/cm-<n>"]}` reads one comment with nothing cut; `@said/whole/<ticket>` reads every comment of a ticket, rounds not yet answered too.

A row made by [relay_answer](../plan-op/relay_answer.md) is one answer, and also has `qs`: for its question `n`, `q`, `rec`, and where he answered it `choice` and `followed` (did he choose what was recommended; `null` when nothing was). An answer to a round registered with [ask_round](../plan-op/ask_round.md) has `to`, that round's comment. A form's answer has empty `words`. A row made from a plain `Flynn <date> <time>: "..."` comment has no `qs`.

At most 50 rows come at once, fewer if `max_bytes` is small. `older` then says what to read next: `get {"ids":["@said/cm-7"]}` gives the rows recorded before `cm-7`. Comments on a voided item are left out.

## Example

```
get {"ids": ["@said"]}
```

## See also

- [relay_answer](../plan-op/relay_answer.md): records an answer with its question
- [ask_round](../plan-op/ask_round.md): registers a round first
- [confirm_said](../plan-op/confirm_said.md) and [dispute_said](../plan-op/dispute_said.md): his taps
- [comment](../plan-op/comment.md): a plain note
