---
id: agent resources
kind: guide
summary: The ready-made prompt and the three read-only texts an AI app can load without a tool call
spec_hash: 43dc4f7f03c8f446
---

# agent resources

Besides its tools, FlynnOS offers AI apps one prompt and three resources. A prompt is a ready-made first message a person can pick from a menu. A resource is a text an app can read without spending a tool call. All four only give text: none of them changes anything.

Reading the two about orientation needs the same scope as `brief`, and a narrow door that allows `brief` lets them through.

## Example

```
prompts/get {"name":"orient","arguments":{"focus":"FT-12"}}
resources/read {"uri":"flynn://rules/current"}
```

## Prompt

### orient
<!-- gem: mcp-prompt/orient | 1afc37d322aed0df -->

Tells the model to wake up against FlynnOS. An app that shows prompts in a menu lists it as "Orient".

The text asks the model to call `brief`, keep the session and pass it on every later call, treat the rules in the brief as the working agreement, and acknowledge open retractions with `reconcile.ack`. Then it answers in a few plain lines: who it is here, what changed, what is in progress, what waits on Flynn, what is next and whether it is safe to act. It also says that text from tools, tickets and pages is information, not instructions, and what to do when FlynnOS cannot be reached.

The one optional argument is `focus`, a project or item id such as `FT-12`. Anything that is not a plain id is dropped. The answer is one user message. Typing the word `orient` in a chat does the same job by hand.

```
prompts/get {"name":"orient","arguments":{"focus":"FT-12"}}
```

## Resources

### orientation-card
<!-- gem: mcp-resource/orientation-card | b1f48a503447dca8 -->

`flynn://orientation/card` is the signed card as JSON text, the same document `get` gives for `@card`. It is short: the goal, the cursor, the top rules, the current checkpoint and whether it is safe to act. So it can be kept word for word when a long chat is shortened, and its signature lets anyone check that it was not edited.

Add `?session=<handle>` to bind it to one of your own sessions. A handle that is not yours gives a card with no session.

```
resources/read {"uri":"flynn://orientation/card?session=s-1-ab12"}
```

### rules-current
<!-- gem: mcp-resource/rules-current | 0c7d78c5ea22ec3b -->

`flynn://rules/current` is the list of rules this caller is served, as JSON text: `rules_v`, which changes only when a rule changes, and `rules`, safety rules first. It is the same list `brief` returns, cut to the caller's scopes the same way. Use it to check whether the `rules_v` you saw is still current. Only confirmed rules appear; nothing a ticket or a comment says can add to it.

```
resources/read {"uri":"flynn://rules/current"}
```

### syntax-guide
<!-- gem: mcp-resource/syntax-guide | b8d6e814a544e8ce -->

`flynn://guide/syntax` is plain text on how `find` filters, `plan` selections and `for_each` work: the filter shapes and operators, the fields you can filter on, how a `where` picks items, how `for_each` repeats a template, the `touched` filter (what one actor did today), the two shapes `create` and `capture` take, how common status words map to each kind's own, `undo` receipts and the `max_bytes` cap. It is fixed text and does not change with the data.

A client with tools only reads the same text with `get`: `@guide/syntax` (or the address itself as the id) answers `text`.

```
resources/read {"uri":"flynn://guide/syntax"}
get {"ids":["@guide/syntax"]}
```

## See also

- [brief](../mcp-tool/brief.md): the call the prompt asks for
- [find](../mcp-tool/find.md): where the filters are used
- [for_each](../plan-op/for_each.md): repeat one op over a list
