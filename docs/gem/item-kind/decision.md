---
id: decision
kind: item-kind
summary: item kind `decision`
spec_hash: 5418ba7f10b56a21
---

# decision

A decision (`F-n`) is one thing that was decided, asked or turned down, kept with the exact words of whoever decided it. It replaces the old ticket kind `decision`: the ticket kind is gone, the numbers are not. A decision keeps the number everyone already cites, and shows it padded to three digits: `F-058`. Typing `F-58` or `F-058` finds the same one.

Fields: `title`*, `status` (proposed, discussing, decided, rejected, withdrawn; default proposed), `decided_at`, `when_text`, `question`, `words` (the owner's exact words, never edited after they are written), `words_label` (owner, owner_confirmed, relayed or relayed_form_yes), `reading` (an agent's reading, kept apart), `options`, `outcome`, `body`, `addenda` (later notes: `title`, `body`, `at` date, and optionally `pos`, the position in the source file, and `heading`, the heading line verbatim), `amends` (parts of other decisions it changes), `source`, `file_pos`, `import_key`, `import_hash` and `tags`.

Examples:
- `{"op":"create","kind":"decision","fields":{"title":"Use the shed for batteries","status":"proposed"}}`
- A decision that replaces another links to it with `supersedes`; whether it is superseded is worked out from links, never stored.

Confirming relayed words (FT-207): `apply {"ops":[{"op":"confirm_words","id":"F-58"}],"idempotency_key":"k-..."}`, alone in its call, puts the form "Is this what you said?" to the calling agent's client (MCP elicitation, form mode) when that client declared the elicitation capability. If the client returns yes, the words go from `relayed` to `relayed_form_yes`. That label means only that the client returned yes: not signed, not owner proof, below `owner_confirmed` (a passkey signature). On decline, cancel, no, a timeout or an answer that does not fit the form, nothing is written. A client without the capability gets `not_supported` with a ready `plan` call that creates a question for Flynn instead. Rule `RC-015` refuses every write of `relayed_form_yes` except the server's own form write (role `agent_form`), whatever the path: a plain update, a template, a create, the Portal, an import. The write is made as the calling agent, and nothing that needs the owner accepts the label.

Why: the words people said and what an agent made of them must never blur together, and a decision must keep the number every note and commit already cites.
