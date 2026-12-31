---
id: @said
kind: registry
summary: What Flynn said, with the question and recommendation where they were recorded
spec_hash: a86d8768588b9d98
---

# @said

The comments that keep his own words, newest first. Read it to find what he answered without searching ticket by ticket.

## What comes back

`get {"ids":["@said"]}` gives `count` (all of them), `shown` and `said`, a list of rows. Each row has `comment`, `item` (the ticket), `label` (`relayed`: an agent typed it), `said_at` (his home clock), `words`, `recorded` (when it was written), `by` (the agent) and `session`. `words` over 400 characters end in `[cut]` and the row has `cut`: true; the comment itself holds them all.

A row made by [relay_answer](../plan-op/relay_answer.md) also has `qs`: for each question `n`, `q`, `rec`, and where he answered it `choice` and `followed` (did he choose what was recommended; `null` when nothing was). A row made from a plain `Flynn <date> <time>: "..."` comment has no `qs`.

At most 50 rows come at once, fewer if `max_bytes` is small. `older` then says what to read next: `get {"ids":["@said/cm-7"]}` gives the rows recorded before `cm-7`. Comments on a voided item are left out.

## Example

```
get {"ids": ["@said"]}
```

## See also

- [relay_answer](../plan-op/relay_answer.md): records an answer with its question
- [comment](../plan-op/comment.md): a plain note
