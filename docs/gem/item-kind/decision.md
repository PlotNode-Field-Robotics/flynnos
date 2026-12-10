---
id: decision
kind: item-kind
summary: item kind `decision`
spec_hash: 39648ee695f1f76c
---

# decision

A decision (`F-n`) is one thing that was decided, asked or turned down, kept with the exact words of whoever decided it. It replaces the old ticket kind `decision`: the ticket kind is gone, the numbers are not. A decision keeps the number everyone already cites, and shows it padded to three digits: `F-058`. Typing `F-58` or `F-058` finds the same one.

Fields: `title`*, `status` (proposed, discussing, decided, rejected, withdrawn; default proposed), `decided_at`, `when_text`, `question`, `words` (the owner's exact words, never edited after they are written), `words_label` (owner, owner_confirmed, relayed or owner_by_form), `reading` (an agent's reading, kept apart), `options`, `outcome`, `body`, `addenda` (later notes: `title`, `body`, `at` date, and optionally `pos`, the position in the source file, and `heading`, the heading line verbatim), `amends` (parts of other decisions it changes), `source`, `file_pos`, `import_key`, `import_hash` and `tags`.

Examples:
- `{"op":"create","kind":"decision","fields":{"title":"Use the shed for batteries","status":"proposed"}}`
- A decision that replaces another links to it with `supersedes`; whether it is superseded is worked out from links, never stored.

Confirming relayed words (FT-207): `apply {"ops":[{"op":"confirm_words","id":"F-58"}],"idempotency_key":"k-..."}`, alone in its call, asks Flynn "Is this what you said?" in a form (MCP elicitation, form mode) when his client declared the elicitation capability. On his yes the words go from `relayed` to `owner_by_form`; on decline, cancel, "no", a timeout or an answer that does not fit the form, nothing is written. A client without the capability gets `not_supported` with a ready `plan` call that creates a question for Flynn instead. `owner_by_form` sits below `owner_confirmed` (a passkey signature) and is never owner proof: only the server writes it (a plan or apply that sets it is refused `not_permitted`), the write is made as the calling agent, and nothing that needs the owner accepts it.

Why: the words people said and what an agent made of them must never blur together, and a decision must keep the number every note and commit already cites.
