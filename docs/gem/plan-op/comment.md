---
id: comment
kind: plan-op
summary: Add a note to an item; it is never locked and changes nothing else
spec_hash: 2ecea0ba7597cb76
---

# comment

Adds a note to an item. Comments only append: they take no version, are never locked by a claim, and merge with any other writer.

## What it needs

- `id`: the item, a listed record such as a ticket. Registry records like categories take no comments.
- `body`: the note, 1 to 4000 characters, not blank.
- `reverses` (optional): the comment (`cm-7`) or receipt (`rc-7`) this note takes back. Send it on a `comment` op in `apply` or `plan`. It is kept on the write's receipt, so one call names one target, and it does not go on a `for_each` template. The old text stays as it was.

Send it one of three ways:

- the `comment` tool, with `id` and `body`, or `comments` (a list of up to 50 of `{id, body}`), and an `idempotency_key`;
- `apply` with `ops` holding `comment` ops (up to 200) and an `idempotency_key`, alone or beside merge-safe ops such as `tag` and `link`, or one guarded `update`;
- in `plan`, alone or beside other ops, also as the `template` of a [for_each](../plan-op/for_each.md): the comments are written in the same ledger batch as the plan when it is applied. They are still never locked: a claim on the item does not stop them.

A comment goes on an item that already exists, not on a `$handle`. It takes no `reason`: the body says it. A `close` or `update` of one item may carry `note` instead, a comment on that item in the same batch.

A batch is all or nothing under one key.

A comment an agent starts with `Flynn YYYY-MM-DD HH:MM: "` (a real date and time on his home clock, then his words in straight or curly quotes) is also read as his words, labelled `relayed`: the receipt marks the time and where the quote is, and they are listed by [@said](../registry/said.md). The body is stored exactly as sent. The quote runs to its closing mark, words quoted inside it included. When that is not certain (no closing quote in the paragraph, or another quote after it, as in two quotes in a row) nothing is read, so that no fragment passes for what he said. A prefix that is not quite that shape is an ordinary comment. To keep the question and your recommendation too, use [relay_answer](../plan-op/relay_answer.md).

## What comes back

Each comment gets an id like `cm-7` and the call a receipt. Read the comments with `get` and view `work`. `undo` keeps comments and lists them under `kept`; a write that only added comments has no `undo`.

## Taking something back

Say what was wrong in the body and name it in `reverses`. FlynnOS can then tell whoever holds the affected work what to check: work written by a session that had been shown the wrong statement, and items linked to the one it sits on. Text that only names it is listed apart and labelled a guess. The list may be incomplete: the read log knows which items a session was shown, not which comments, so check it and do not take what is missing as untouched. For a whole item that was wrong, link the right one to it with `corrects`.

Only Flynn withdraws his own words, a live rule or a decided decision. Anyone else's `reverses` or `corrects` on those is listed as `questioned by an agent, still stands`, with who and why.

## When it fails

- `invalid_argument`: an unknown key (a comment is `op`, `id`, `body`, `reverses`), an id that is not an item, a blank or too long body, an item that takes no comments, or a `reverses` that is not `cm-n` or `rc-n` or is a second target in the call. One bad comment refuses the whole batch and names each.
- `not_found`: no such item, or no such comment or receipt to reverse.
- `not_supported`: comments beside an op that needs a plan in `apply`; plan them together.

## Example

```
{"ops":[{"op":"comment","id":"FT-12","body":"Blocked on the schema; see FT-1."}],"idempotency_key":"k-<new key>"}
```

## See also

- [comment](../mcp-tool/comment.md): the tool
- [apply](../mcp-tool/apply.md): takes it inline
- [undo](../plan-op/undo.md): keeps comments
