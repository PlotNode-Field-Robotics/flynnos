---
id: @codex/diff
kind: registry
summary: What changed between two versions of an article, field by field
spec_hash: c89ef10109eb1550
---

# @codex/diff

Shows what changed in one article between two of its versions. Read it before you roll an article back.

## What comes back

Put the article and two version numbers after the name: `@codex/diff/CDX-3/2/4`. The answer is `id`, `from`, `to` and `changes`. Each change has `field` and either `diff`, for text, or `from` and `to`, for other values. A text `diff` is a line diff: `-` removed, `+` added, and two unchanged lines around each change. Two texts too large to compare line by line get a note saying so.

An id that is not an article, or a missing or unknown version (0 or past the current one), answers with `error` (what is wrong; for a version, the versions the article has), `usage` and `known` (every Codex read) instead of a diff. With nothing after the slash you get a usage line.

## Example

```
get {"ids": ["@codex/diff/CDX-3/2/4"]}
```

## See also

- [versions](../registry/codex_versions.md): the list of versions to pick from
- [rollback_article](../plan-op/rollback_article.md): go back to one
- [codex](../registry/codex.md): the Codex landing
