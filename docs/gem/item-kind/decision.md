---
id: decision
kind: item-kind
summary: item kind `decision`
spec_hash: 0ad5fab7a328d18f
---

# decision

A decision (`F-n`) is one thing that was decided, asked or turned down, kept with the exact words of whoever decided it. It replaces the old ticket kind `decision`: the ticket kind is gone, the numbers are not. A decision keeps the number everyone already cites, and shows it padded to three digits: `F-058`. Typing `F-58` or `F-058` finds the same one.

Fields: `title`*, `status` (proposed, discussing, decided, rejected, withdrawn; default proposed), `decided_at`, `when_text`, `question`, `words` (the owner's exact words, never edited after they are written), `words_label` (owner, owner_confirmed or relayed), `reading` (an agent's reading, kept apart), `options`, `outcome`, `body`, `addenda` (later notes: `title`, `body`, `at` date, and optionally `pos`, the position in the source file, and `heading`, the heading line verbatim), `amends` (parts of other decisions it changes), `source`, `file_pos`, `import_key`, `import_hash` and `tags`.

Examples:
- `{"op":"create","kind":"decision","fields":{"title":"Use the shed for batteries","status":"proposed"}}`
- A decision that replaces another links to it with `supersedes`; whether it is superseded is worked out from links, never stored.

Why: the words people said and what an agent made of them must never blur together, and a decision must keep the number every note and commit already cites.
