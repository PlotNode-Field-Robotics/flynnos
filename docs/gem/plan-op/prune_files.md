---
id: prune_files
kind: plan-op
summary: Detach old versions of large files on a Codex article
spec_hash: d2c31ea12c2e62b9
---

# prune_files

Detaches the old versions of an article's large files. A file of 1 MiB or more keeps its newest 5 versions (the same filename attached again is a new version); smaller files keep every version. It stands for a `for_each` of `detach`.

## What it needs

- `id`: the article, like `CDX-3`.

## What comes back

A `for_each` with one `detach` per prunable link. `get CDX-3` shows them as `prunable` in `computed.files`. Detaching frees no space: nothing is deleted automatically, so the bytes stay in the store. Nothing prunes by itself.

Nothing to prune (no file has versions past the last 5) is not a failure: the op answers `no_change` as a warning and the rest of the plan runs.

## When it fails

- `invalid_argument`: `id` is not a live article, or an unknown property.
- `not_permitted`: a `words` article is Flynn's own words and only the owner may detach from it (`CDX-010`).

## Example

```json
{"op":"prune_files","id":"CDX-3"}
```

## See also

- [detach](../plan-op/detach.md): detach one file version
- [attach](../plan-op/attach.md): a file attached again is a new version
- [for_each](../plan-op/for_each.md): what this turns into
