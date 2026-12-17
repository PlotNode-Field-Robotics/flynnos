---
id: decision
kind: item-kind
summary: One thing that was decided, asked or turned down, kept with the exact words of whoever decided it
spec_hash: 5418ba7f10b56a21
---

# decision

A decision (`F-n`) is one thing that was decided, asked or turned down, kept with the exact words of whoever decided it. It keeps what was said apart from what an agent made of it. Use a `question` when nobody has decided yet and you need an answer, and a `rule` when a decision turns into a standing statement agents must follow.

A decision shows its number padded to three digits, such as `F-058`, and `F-58` finds the same one. It replaces the old ticket kind `decision`, and keeps the numbers every note already cites.

## Fields

| Field | What goes in it |
|---|---|
| `title` | Required. What was decided or asked, up to 200 characters. |
| `status` | `proposed` (the default), `discussing`, `decided`, `rejected` or `withdrawn`. Whether it is superseded is worked out from links, never stored. |
| `decided_at` | When it was decided, a date or a date with a time and offset |
| `when_text` | The time as written, up to 40 characters, when it is not a proper date |
| `question` | What was asked, up to 1000 characters |
| `words` | The owner's exact words, in Markdown, up to 8192 characters. Never changed once set. |
| `words_label` | Who stands behind the words: `owner`, `owner_confirmed`, `relayed` or `relayed_form_yes`. Needed when `words` is set. |
| `reading` | An agent's reading of the words, kept apart from them, up to 8192 characters |
| `options` | The options that were considered, up to 8 texts of at most 200 characters |
| `outcome` | One paragraph on what was decided, up to 2000 characters |
| `body` | The decided points as written, in Markdown, up to 65,536 characters |
| `addenda` | Later notes, up to 10, each `{at, title, body}` with `title` and `body` required, and optionally `pos` (the place in the source file) and `heading` (the heading line, word for word) |
| `amends` | The parts of other decisions it changes, up to 20 ids such as `F-004.5` |
| `source` | Where it came from, such as the chat day and where it was said, up to 300 characters |
| `file_pos` | The position in the source file the decision was imported from |
| `import_key`, `import_hash` | Set by an importer: where it found the decision (`repo:path#anchor`), and the sha256 of the imported bytes |
| `tags` | Up to 20 short labels |

## What is refused

- Changing `words` once it is set, by anyone, and changing the kind of a decision that has words (rule `RC-010`). To correct it, add an addendum, or write a new decision that supersedes it.
- Anyone but the owner voiding, closing, moving or retyping a decision with status `decided`, or changing any of its fields but `reading`, `tags` and new `addenda` (the addenda already there stay): its title, body, words, status and the rest stay as decided, however it came in (rule `RC-016`). The importer bringing in a newer import, and the server's confirm form raising `words_label`, are the exceptions. To change a decided decision, add an addendum or a comment, or write a new decision that amends it and ask the owner to decide it.
- Setting `words` without a `words_label` (rule `RC-013`).
- Anyone but the owner writing or changing the labels `owner` and `owner_confirmed` (rule `RC-012`). An agent that wrote words down uses `relayed`.
- Anyone but the server's own confirm form writing `relayed_form_yes` (rule `RC-015`).
- A decision with status `decided` that has no `decided_at` (or `when_text`), or has none of `words`, a `references` link to a `words` article, or a `source` (rule `RC-011`).

## Example

```
{"op":"create","kind":"decision","fields":{"title":"Use the shed for batteries","status":"decided","decided_at":"2026-12-10","source":"chat, 10 December","outcome":"The batteries go in the shed."}}
```

A decision that replaces another links to it with `supersedes`.

## Confirming relayed words

When an agent wrote down what the owner said, the label is `relayed`. The `confirm_words` change, alone in its call, asks the agent's client "Is this what you said?" when the client can show a form: `{"op":"confirm_words","id":"F-58"}`. If it returns yes, the label becomes `relayed_form_yes`. That means only that the client said yes. It is not signed and not owner proof, and it ranks below `owner_confirmed`. Nothing that needs the owner accepts it. On no, cancel, a timeout or an answer that does not fit, nothing is written. A client that cannot show the form gets `not_supported` and a ready plan that makes a question for Flynn instead.

## See also

- [legacy_decision](../item-kind/legacy_decision.md): the older numbered series, kept as written
- [rule](../item-kind/rule.md): a standing statement that comes from decisions
- [question](../item-kind/question.md): something still waiting for a decision
- [article](../item-kind/article.md): a `words` article holds the owner's words in parts
- [link](../plan-op/link.md): how to link a decision to the one it replaces
