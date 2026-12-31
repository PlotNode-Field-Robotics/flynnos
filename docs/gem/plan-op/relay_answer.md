---
id: relay_answer
kind: plan-op
summary: Write down what Flynn was asked and what he answered, as one comment per answer on a ticket
spec_hash: 5967f736d4710c90
---

# relay_answer

Records his answer together with the questions and what you recommended. When he answers in chat, send this instead of typing the context by hand: the server writes one comment on the ticket for each answered question, and keeps the same facts as data in that write's receipt, labelled `relayed` (an agent typed it). It is for agents; no other caller may use it.

## What it needs

There are two forms. If the round was registered with [ask_round](../plan-op/ask_round.md), send `to` (its comment, `cm-7`), `answers`, `words` and `said_at`; the questions come from that comment. If it was not, send `about` and `qs` with the answer, as below.

- `about`: the id of the ticket the comments go on.
- `weight`: optional, `small` or `design`.
- `qs`: the 1 to 8 questions he was asked, each with:
  - `n`: its number, 1 to 8, used once;
  - `q`: the question, one line of up to 2000 characters;
  - `choices`: 2 to 8 one-line texts, `["yes","no"]` when left out (`none` and `other` are reserved);
  - `rec`: what you recommended, one of the choices or `"none"`;
  - `why`: optional, one line of reason, up to 200 characters;
  - `gate`: optional, what a yes unblocks, one of `merge`, `deploy`, `restart_service`, `install`, `config_change`, `limit_change`, `close_as`, `ui_look`, `design_choice`, `rule_change`, `ci_change`, `scope_cut`, `buy`, `delete`, `reboot`, `power`, `other`. Give it: it is how answers are grouped later;
  - `pos`: optional, what outside AIs picked, as name to choice, at most 6.
- `answers`: at least one `{n, choice}`. `choice` is one of that question's choices or `"other"`. A question he did not answer is left out.
- `words`: his own words, at most 400 characters. Quote only the deciding sentences; never a transcript. In a comment's text line breaks become spaces; the receipt keeps them. A long question is cut in a comment that cannot hold it, with `[cut: get @said/whole/<ticket>]`; the record keeps all of it, and a decision record holds it whole in its `body`.
- `said_at`: when he said it, on his home clock, as `YYYY-MM-DDTHH:MM` with no offset.

Send it to `apply` in `ops` (with or without other merge-safe ops), or in `plan` beside other ops.

## What comes back

One comment for each answered question, each with that question, your recommendation, what he chose, his words and the time, so he can confirm or dispute each answer on its own. A question you send with `qs` and he left open is kept with the first. For each answer the server works out `followed`: did he choose what you recommended, or nothing when `rec` is `none`. [@said](../registry/said.md) lists them.

For a `design` round the server also writes one decision record per answered question, with its `options`, the choice as `outcome` and his words labelled `relayed`. An `other` answer leaves it `discussing`. The same answer relayed again writes no second record.

A plain comment that starts `Flynn 2026-03-09 17:29: "his words"` is also listed, with his words and the time but no question.

## When it fails

- `invalid_argument`: a choice the question did not offer, a `rec` that is not a choice, `words` over 400 characters, `q` over 2000, more than 8 questions, an answer for a question that is not in `qs`, a `gate` that is not on the list, an unknown key, a `to` that is not the comment of a registered round, or a comment that would be over 4000 characters.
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

- [ask_round](../plan-op/ask_round.md): registers the questions first
- [comment](../plan-op/comment.md): a plain note
- [@said](../registry/said.md): everything kept of what he said
- [apply](../mcp-tool/apply.md): takes it inline
