---
id: add_claim
kind: plan-op
summary: Add one claim to a Codex article, keeping the claims it has
spec_hash: 4b60bc18227a042c
---

# add_claim

Adds one claim to the end of an article's claims. One `add_claim` per article per call. The claims already there stay. Use it instead of `update` with `set.claims`, which replaces the whole list.

## What it needs

- `id`: the article, like `CDX-3`.
- `claim`: `{text, mark, applies, source, at}`, checked like any claim. `text` and `mark` are required.
- `expected_version` (optional): the article's version from a read, like `v:5`. Left out, the plan uses the version it reads, so a write between plan and apply is still a conflict.

## What comes back

One `update` that sets `claims` to the claims there now plus the new one. The new claim gets the next claim id (`c4` after `c3`); the others keep theirs.

## When it fails

- `invalid_argument`: `id` is not a live article, `claim` is missing or not an object, the claim is not valid, or an unknown property.
- `not_permitted`: the claim is marked `flynn-saw` and the writer is not Flynn (rule `CDX-014`). Mark it `source-says` and name the source.
- `conflict`: the article changed since `expected_version`. Read again.
- `illegal_state`: an earlier op of the same call already changed the article's claims (a second `add_claim` included); the earlier change would be lost. Send it in its own call, or set the whole list once with `update`.

## Example

```json
{"op":"add_claim","id":"CDX-3","claim":{"text":"Holds 5 quarts","mark":"source-says","source":"manual p. 42"}}
```

## See also

- [article](../item-kind/article.md): what a claim is
- [update](../plan-op/update.md): the core op it becomes
