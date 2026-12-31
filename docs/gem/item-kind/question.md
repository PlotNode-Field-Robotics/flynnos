---
id: question
kind: item-kind
summary: Something that needs an answer from Flynn, with options, a recommendation and a place for his own words
spec_hash: 8a17557aca4cfe9a
---

# question

A question (`FT-n`) is something that needs an answer, usually from Flynn, such as which charger to buy. It can carry the options and a recommendation, and it holds his answer in his own words. Only the owner writes the answer. Use a `decision` when you are recording something that was already decided, and a `task` when nobody has to choose.

## Fields

Besides the fields every ticket has, a question has five:

| Field | What goes in it |
|---|---|
| `choices` | The options, as a list of up to 8 texts of at most 200 characters each |
| `recommendation` | The asker's pick and why, at most 500 characters |
| `answer` | The owner's answer, word for word, at most 8192 characters. Only the owner may set it, by any route. |
| `import_key` | Set by an importer, so a re-run finds the question again: `repo:path#anchor`, at most 200 characters |
| `import_hash` | Set by an importer: the sha256 of the imported bytes, at most 64 characters |

All ticket kinds share the fields `subject`* (one line, at most 80 characters; put the rest in `body`), `status`, `category` (a code from `@categories`; default `unsorted`), `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

The usual way to ask is the `ask` change. It makes the question with status `asked` and links it to the tickets it is about, with a `blocks` link from the question to each. Each of those tickets that is still open and has a plain `waiting` status is set to it, with `waiting_on` set to `owner`; a purchase, maintenance ticket or idea keeps its status and is only blocked. One `ask` may name up to 20 tickets in `on`.

```
{"op":"ask","as":"$q","subject":"Which charger?","choices":["Model A","Model B"],"recommendation":"Model A: it fits the shed panel","on":["FT-12"]}
```

A plain create works too, and is the way to make a question that is not yet put to anyone, at status `open`:

```
{"op":"create","kind":"question","fields":{"subject":"Which charger?"}}
```

The owner answers with `answer`. It sets the answer, moves the question to `answered` and closes it as done:

```
{"op":"answer","id":"FT-80","expected_version":"v:2","answer":"Model B, the cheaper one."}
```

## What is refused

- Anyone but the owner using `answer`, or setting `answer` any other way (a create, an update, a kind change).
- Anyone but the owner putting a question at `asked` without `ask`.
- A non-owner marking a question `answered`, or closing it as done, when it has no answer (rule `TK-015`). The same rule stops them changing the kind of an unanswered question.
- A non-owner voiding or retyping a question that holds the owner's answer, or changing its `answer`, `subject`, `body`, `choices`, `recommendation`, `import_key` or `import_hash` (rule `TK-017`). Anyone may still close, reopen, tag or link it, and comment on it; a new question can link to it.
- A non-owner closing or voiding an unanswered question without a `reason` (rule `TK-016`). They may drop it, with that `reason`, by setting `resolution` to `wont_do`, `duplicate` or `obsolete`.

## See also

- [decision](../item-kind/decision.md): something already decided, kept in the deciders' words
- [task](../item-kind/task.md): a job where nobody has to choose
- [ask](../plan-op/ask.md): how to put a question to the owner
- [answer](../plan-op/answer.md): how the owner answers
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`open` is not started. `asked` has stopped, waiting for Flynn. `answered` and `dropped` are closed. Finish a question with `answer` (the owner) or `close`, and bring it back with `reopen`, which puts it at `open`.

### open
<!-- gem: status/question.open | 262ad81e715714f1 -->

Written down, and not yet put to anyone. A new question starts here, and a reopened one comes back here. A question may stay open while you gather the options.

### asked
<!-- gem: status/question.asked | 878ead7c73fb51d1 -->

The question is with Flynn, and nothing can move until he answers. Use `ask`, which also marks the tickets it is about as waiting on him. An asked question shows in the lane that needs Flynn, unless its `start` is still ahead (he put it off until then). Unlike other waiting statuses, it needs no `waiting_on`: it waits on the owner by what it is.

### answered
<!-- gem: status/question.answered | 6cab1d52052f070d -->

Flynn has answered, and the question is closed with the resolution `done`. The owner's `answer` op does this in one step. The words in `answer` are his, and nobody else may write them.

### dropped
<!-- gem: status/question.dropped | 4ab9ec20c822ee00 -->

Closed without an answer: nobody needs it now. Close into it with `resolution` set to `wont_do`, `duplicate` or `obsolete` (with none, it is recorded as `wont_do`). A non-owner must give a `reason`. A `duplicate` also needs a `duplicates` link to the question it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-80","expected_version":"v:2","resolution":"obsolete","reason":"the shed plan changed"}
```
