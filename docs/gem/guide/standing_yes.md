---
id: standing yes
kind: guide
summary: A rule you confirm that lets one kind of action go ahead without asking you until a date
spec_hash: 45bdc76500bebd9f
---

# standing yes

If you keep saying yes to closing the same sort of finished ticket, FlynnOS can suggest that you stop being asked. Think of telling a helper "you never need to ask me that again, until spring". Today nothing is connected, so you are still asked everything.

## Switching it on

It takes both: a setting in the program, and a rule you confirm yourself with your passkey, whose text is exactly `Standing yes is switched on.` An agent cannot do either half for you, and a settings line alone does nothing.

## What may be covered

One thing: closing a finished ticket as done (`close_done`). The ticket is a task, bug, chore or build that an agent made, with every acceptance line done and no open child. This is read from the action itself, never from how a question is worded.

A question is never covered. Nothing else is either: power equipment, keys and sign-ins, wiping or deleting, spending money, anything public, rules, and standing yeses themselves are always asked. Adding a kind of action is a code change with its own review.

## How one is proposed

A report, for you only, lists a ticket category when all of these hold:

- at least 8 yes answers to `close_as` questions that you confirmed yourself (`owner_confirmed` or `owner`);
- at least 14 days between the first and the last;
- each one was the recommended answer;
- no no, and nothing you marked wrong.

Words an agent typed (`relayed`), a form an app showed (`relayed_form_yes`) and `standing` answers never count.

## The rule

It is an ordinary `rule`. It goes live only when you confirm it. Its `text` is exactly:

```
Standing yes for close_done on shed tickets, from 2027-01-01 until 2027-03-30.
```

Its `applies_to` is `["op:close"]`. It runs 90 days at most. An agent cannot move the dates in the text without taking the rule out of `live`. `review_on` can end it sooner, never later. After the end date you are asked again.

## In use

A covered close is recorded as `standing` with the rule and its end date. One write in ten, picked by the receipt number, still comes to you marked "spot check". If you do not say yes to a spot check, or you mark a `standing` answer wrong, the rule is suspended and the report says so. To bring it back, confirm a rule with a later `from` date.

## See also

- [@said](../registry/said.md): the answers you gave
