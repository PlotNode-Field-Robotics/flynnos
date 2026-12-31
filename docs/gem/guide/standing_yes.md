---
id: standing yes
kind: guide
summary: A rule you confirm that answers one kind of yes/no question for you until a date
spec_hash: 45bdc76500bebd9f
---

# standing yes

If you keep saying yes to the same sort of question, FlynnOS can suggest that you stop being asked it. Think of telling a helper "you never need to ask me that again, until spring". Nothing changes until you confirm it. It is **off** unless the setting is turned on, and it is not connected to `ask_round` yet, so no question is answered for you today.

## What kind means

A kind is two things: the ticket's category (as it was when you were asked) and the question's `gate` word, such as `merge`.

## How one is proposed

A report, for you only, lists a kind when all of these hold:

- at least 8 yes answers that you confirmed yourself (`owner_confirmed` or `owner`);
- at least 14 days between the first and the last;
- each one was the recommended answer;
- no no, and nothing you marked wrong.

Words an agent typed (`relayed`), a form an app showed (`relayed_form_yes`) and `standing` answers never count.

## The rule

It is an ordinary `rule`. It goes live only when you confirm it. Its `text` is exactly:

```
Standing yes for merge questions on shed tickets, from 2027-01-01 until 2027-03-30.
```

Its `applies_to` is `["op:ask_round"]`. It runs 90 days at most. An agent cannot move the dates in the text without taking the rule out of `live`. `review_on` can end it sooner, never later. After the end date you are asked again.

## In use

A yes/no question with yes recommended, of a live kind, is answered `standing` with the rule and its end date. One write in ten, picked by the receipt number, still comes to you marked "spot check". If you do not say yes to a spot check, or you mark a `standing` answer wrong, the rule is suspended and the report says so. To bring it back, confirm a rule with a later `from` date.

## Never covered

Power equipment, deleting or wiping, buying or paying, rebooting or restarting a device, rule changes, CI changes, design choices, scope cuts, and anything about secrets, private data or owner proof. A question with no `gate` is always asked. The words of the question and its ticket are checked too, because whoever asks picks the gate. A safety rule is never weakened by a standing yes.

## See also

- [@said](../registry/said.md): the answers you gave
