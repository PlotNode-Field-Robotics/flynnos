---
id: review_article
kind: plan-op
summary: Flynn's "I've read it" for one version of a Codex article
spec_hash: bf3bed3492ba1fc3
---

# review_article

Marks an article as read by Flynn at the version he read. It is the receipt behind the Portal's I've read it button. Any later change by someone else shows the article as unchecked again; his own edits do not.

Only Flynn writes one: the owner, or Flynn signed in on the Portal. An agent cannot, by this op or by setting `reviewed` itself (rule `CDX-015`).

## What it needs

- `id`: the article, like `CDX-3`.
- `expected_version`: the version he read, like `v:5`. It must be the article's version now.

## What comes back

One `update` that sets the article's `reviewed` field to the version read. The write is itself a new version (read `v:5`, the receipt makes `v:6`); it is his, so the article stays checked.

## When it fails

- `not_permitted`: the writer is not Flynn. Leave it: the article shows unchecked until he reads it.
- `invalid_argument`: `id` is not a live article, `expected_version` is missing or not like `v:5`, or an unknown property.
- `conflict`: the article changed since that version. Read it again, then mark the new version.

## Example

```json
{"op":"review_article","id":"CDX-3","expected_version":"v:5"}
```

## See also

- [article](../item-kind/article.md): the review state every read shows
- [update](../plan-op/update.md): the core op it becomes
