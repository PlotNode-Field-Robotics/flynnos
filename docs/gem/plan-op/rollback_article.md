---
id: rollback_article
kind: plan-op
summary: Make a Codex article read as it did at an earlier version
spec_hash: ef0aa6f46dc2b439
---

# rollback_article

Makes an article read as it did at version `to`. It is a new version on top; the versions between stay in history.

## What it needs

- `id`: the article, like `CDX-3`.
- `to`: the version to go back to, a number above 0.
- `expected_version`: the article's current version from a read, like `v:5`.

## What comes back

One `update` that sets back every field that differs and removes fields the old version did not have. Files are not touched: they have their own versions. Flynn's own marks are not touched either: his review receipt (`reviewed`), his pin and his star stay as they are, and a claim he marked `flynn-saw` is kept as it stands now. The claims come back with the ids they had.

A rollback never undoes Flynn's own words: it goes back no further than the last version he wrote himself (his pin, star or receipt alone do not count), and a `words` article is never rolled back.

## When it fails

- `invalid_argument`: `id` is not a live article, `to` or `expected_version` is missing, or an unknown property.
- `not_found`: `to` is above the article's current version. `get @codex/versions/CDX-3` lists versions.
- `illegal_state`: it already reads that way.
- `not_permitted`: `to` is older than Flynn's last own edit, or the article is (or was at `to`) a `words` article. Pick a version after his edit.
- `conflict`: `expected_version` is old. Read again.

## Example

```json
{"op":"rollback_article","id":"CDX-3","to":2,"expected_version":"v:5"}
```

## See also

- [codex_versions](../registry/codex_versions.md): list an article's versions
- [update](../plan-op/update.md): the core op it becomes
