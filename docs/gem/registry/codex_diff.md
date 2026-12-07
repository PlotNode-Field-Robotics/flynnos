---
id: @codex/diff
kind: registry
summary: `get` registry @codex/diff
spec_hash: c89ef10109eb1550
---

# @codex/diff

What changed between two versions of an article, field by field. Text fields come back as a line diff (`-` removed, `+` added, two lines of context); other fields as `from` and `to`.

`get {"ids":["@codex/diff/CDX-3/2/4"]}` gives `{id, from, to, changes:[{field, diff | from, to}]}`.

Why: the editor's history shows "v6 to v7" before you roll back.
