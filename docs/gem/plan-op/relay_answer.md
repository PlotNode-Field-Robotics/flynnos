---
id: relay_answer
kind: plan-op
summary: Write down what Flynn was asked and what he answered, as one comment on a ticket
spec_hash: 2e398e5e84ad38d9
---

# relay_answer

Records his answer together with the questions and what you recommended. When he answers in chat, send this instead of typing the context by hand: the server writes one comment on the ticket from what you send, and keeps the same facts as data in that write's receipt, labelled `relayed` (an agent typed it). It is for agents; no other caller may use it.

## What it needs

- `about`: the id of the ticket the comment goes on.
- `qs`: the 1 to 8 questions he was asked, each with:
  - `n`: its number, 1 to 8, used once;
  - `q`: the question, one line of up to 200 characters;
  - `choices`: 2 to 8 one-line texts, `["yes","no"]` when left out (`none` and `other` are reserved);
  - `rec`: what you recommended, one of the choices or `"none"`;
  - `why`: optional, one line of reason, up to 200 characters;
  - `gate`: optional, what a yes unblocks, one of `merge`, `deploy`, `restart_service`, `install`, `config_change`, `limit_change`, `close_as`, `ui_look`, `design_choice`, `rule_change`, `ci_change`, `scope_cut`, `buy`, `delete`, `reboot`, `power`, `other`. Give it: it is how answers are grouped later.
- `answers`: at least one `{n, choice}`. `choice` is one of that question's choices or `"other"`. A question he did not answer is left out.
- `words`: his own words, at most 400 characters. Keep only the deciding sentences; never a transcript. In the comment's text line breaks become spaces; the receipt keeps them.
- `said_at`: when he said it, on his home clock, as `YYYY-MM-DDTHH:MM` with no offset.

Send it to `apply` in `ops` (with or without other merge-safe ops), or in `plan` beside other ops.

## What comes back

One comment (`cm-7`) with the question, your recommendation, what he chose, his words and the time. For each answer the server works out `followed`: did he choose what you recommended, or nothing when `rec` is `none`. [@said](../registry/said.md) lists them.

A plain comment that starts `Flynn 2026-03-09 17:29: "his words"` is also listed, with his words and the time but no question.

## When it fails

- `invalid_argument`: a choice the question did not offer, a `rec` that is not a choice, `words` over 400 characters, more than 8 questions, an answer for a question that is not in `qs`, a `gate` that is not on the list, an unknown key, or a comment that would be over 4000 characters.
- `not_found`: no such ticket.
- `not_permitted`: the caller is not an agent.

A batch is all or nothing under one key.

## Example

```
{"ops":[{"op":"relay_answer","about":"FT-12",
  "qs":[{"n":1,"q":"Keep the old shed light?","rec":"yes","why":"it still works"}],
  "answers":[{"n":1,"choice":"yes"}],
  "words":"yes keep it","said_at":"2026-03-09T17:29"}],
 "idempotency_key":"k-<new key>"}
```

## See also

- [comment](../plan-op/comment.md): a plain note
- [@said](../registry/said.md): everything kept of what he said
- [apply](../mcp-tool/apply.md): takes it inline
