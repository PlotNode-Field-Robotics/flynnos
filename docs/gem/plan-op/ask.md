---
id: ask
kind: plan-op
summary: Put a question to the owner and make the tickets it blocks wait for the answer
spec_hash: 573f01b69d6980fe
---

# ask

Makes a `question` and says which tickets are waiting for it. Each of those tickets that is open and has a plain `waiting` status moves to it with `waiting_on` set to `owner`, in the same step. A purchase, a maintenance ticket or an idea keeps its status and is only blocked, since `ordered`, `waiting_parts` and `parked` mean something else.

## What it needs

- The question's own fields, flat or inside `fields`: `subject` (one line), and optionally `choices`, `recommendation` (Claude's pick and why) and `body`. A field given twice is refused.
- `on`: one existing ticket id, or a list of up to 20, that wait for the answer. Each gets a `blocks` link from the question. A `$handle` is refused: make the new ticket waiting instead. The question takes the `category` and parent of the first of them unless it names its own category. A `waiting_on` the ask replaces (such as `agent:qa`) is named in the preview as `waiting_on_was`.
- `as`: optional handle for the question, like `$q`.

Do not send `status`: `ask` sets it to `asked`. Only the owner can answer it later, with `answer`.

## What comes back

A plan row for the new question and a row `waiting` for each ticket, with its status `from` and `to`, or `already_waiting` when it already waited on the owner. A ticket that is closed or has no plain `waiting` status is only linked. After `apply`, `created_ids` holds the question's id.

## When it fails

- `invalid_argument`: no `subject`, `status` given, a `$handle` in `on`, an id named twice, or more than 20.
- `not_found`: a ticket in `on` does not exist.
- `locked`: someone else claimed one of the tickets.
- `not_supported`: the store has no questions.

## Example

```
{"op":"ask","subject":"Which cable for the shed light?","choices":["2 m","5 m"],"recommendation":"5 m, it reaches the box","on":["FT-12"],"as":"$q"}
```

## See also

- [answer](../plan-op/answer.md): the owner's reply
- [question](../item-kind/question.md): its fields and statuses
- [create](../plan-op/create.md): ask counts as one create
