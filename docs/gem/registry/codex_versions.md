---
id: @codex/versions
kind: registry
summary: Every version of an article: who changed it, when and why
spec_hash: 01c7bc63b8dd116f
---

# @codex/versions

Lists the versions of one article, oldest first, so you can pick one to compare or go back to.

## What comes back

Put the article after the name: `@codex/versions/CDX-3`. The answer is `id`, `current` (the current version number) and `versions`. Each version has `v`, `at`, `by`, `what` (the kind of change), `fields` (what it touched) and `reasons`, a list, left out when there is none.

An id that is not an article answers with `error` (what is wrong), `usage` and `known` (every Codex read) instead of an item. With nothing after the slash you get a usage line.

## Example

```
get {"ids": ["@codex/versions/CDX-3"]}
```

## See also

- [diff](../registry/codex_diff.md): what changed between two versions
- [rollback_article](../plan-op/rollback_article.md): go back to one
- [codex](../registry/codex.md): the Codex landing
