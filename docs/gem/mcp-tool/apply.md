---
id: apply
kind: mcp-tool
summary: Apply a plan (all or nothing)
spec_hash: 0ffaa17fd4fda681
---

# apply

Writes: yes

Commits a plan from `plan`, or a short list of changes that need no plan. All of it is written or none of it, in one step, under one idempotency key.

## What it needs

- `idempotency_key` (required): 8 to 128 characters, new for each different request. Send the same key and the same request again to retry safely: you get the first answer back with `replayed: true` and nothing is written twice. The same key with a different request is refused.
- `plan_id`: the id `plan` returned, like `pl-7`. Send exactly one of `plan_id` or `ops`.
- `ops`: 1 to 200 operations that need no plan, because they cannot conflict with another writer:
  - `capture`, or a `create` of the capture kind or of a kind that stands alone (a reading, a `status_update`) with only its own fields: no parent, links or handle;
  - a plugin op that touches only append-only records, such as [record_meter](../plan-op/record_meter.md);
  - `tag` and `untag` by `id`, with no version;
  - `link` of `from` to `to` by id, with no version (never a `$handle`), see [link](../plan-op/link.md);
  - one `update` of one item with `id`, `expected_version`, an object `set` and at most a `reason` and a `note` (all inside the op in `ops`, not beside `ops`);
  - one `close` (optionally `resolution`, `status`) or `reopen` (optionally `status`) of one item with `id` and `expected_version`, and at most a `reason` and a `note`. An `undo` is always planned;
  - `comment` ops, alone or beside the ops above, in the same batch, see [comment](../plan-op/comment.md);
  - `add_asset`, one or several alone, see [add_asset](../plan-op/add_asset.md): a new asset with photos and links in one call;
  - `mark_seen`, alone, see [mark_seen](../plan-op/mark_seen.md);
  - `confirm_words`, alone, see [confirm_words](../plan-op/confirm_words.md);
  - read-only `device` ops, see [device](../plan-op/device.md).
- `plan_id` of a Kora scoring plan (`pl-k3`) with `expect_rows`, the plan's `rows` (it must match): stores the marks of [kora_score](../plan-op/kora_score.md) and [kora_miss](../plan-op/kora_miss.md) as an agent's. Those ops never go inline.
- `claim`: `{"id":"cl-3","token":"..."}`, the claim you hold. A plan already carries it. Give it here only for an inline `update`, `close` or `reopen`.
- `release_after`: true releases that claim after the write went through. It needs `claim`, or a plan made with one; without either nothing is written. The result says `data.released`, or `data.released.failed` with the `release` call to make, and the edit stands either way. A retry with the same key replays the write and names the release that landed; if none did, `data.released.failed` says so, and a retry that sends `claim` finishes it.
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `apply` is gated by the freshness gate, except for `mark_seen` and read-only device ops. A session with no model on record gets `model_warning` once, see [brief](../mcp-tool/brief.md).

## What comes back

Result shape `write-result/0.2`. `mws` is the write result: `outcome` (`applied`, `replayed`, `no_change` or `unknown`), `operation`, `applied_count`, `items` (each item written with its new `version`, the same one `get` returns: a close or reopen together with its status moves it once; an item that only got or lost a file is listed too, with no version change), `changed` (every field path the write changed on the item; with several items each `items` row carries its own `changed`) and `read_with`, the `get` that reads it back. `data` adds only what `mws` does not: `created` and `created_ids`, `comments` (the `cm-N` ids of comments in the batch) and `comment_items` (the same, paired: `{"comment":"cm-3","item":"FT-12"}`, so each id is tied to its item), `links_added` (the `LK-n` ids of links this write made; a removed link is under `links_removed`, never in it; `links` says the same as `links_added` for one more release, then goes), `ledger` (`receipt`, `first_seq`, `records`, `head`), `receipt`, `warnings` (a comment repeated word for word on the same item in one batch warns `duplicate_comment`), `replanned` and `undo`, the `undo` op you may send to `plan` (its `tool`) within 15 minutes when that write can be undone. When every op was already true (`no_change`), nothing is committed: there is no `ledger`, `receipt` or `undo`, and a retry with the same key answers `no_change` again.

`data.receipt` says where the write sits on the chain: `seq_first`, `seq_last`, `record_hash` (full), `tree_size` and `checkpoint` (left out until a signed checkpoint covers it). Every write tool returns one.

If an id the plan showed in `would_assign` was taken first, `data.would_assign_moved` lists `{was, now}`. Use `now`.

## When it fails

Nothing is written. `error.code`, `error.message`, `error.problems` and `error.legal_next` say what to do.

- `plan_not_found` or `plan_expired`: the plan was never made, was used already, ran out (10 minutes) or the server restarted. Plan again. `cause: "applied"` or `"spent"` says the plan was used (applied, or refused); a plan refused only because an item is `locked` stays usable until it expires. With `cause: "other_session"` the plan is still there but was made in another session of yours: send apply again with the session you planned with.
- `conflict`: a version is stale. `error.conflicts` has one row per item with who changed what, `current_state` and a `replan` when it is safe. Read, then plan again. A planned `tag`, `untag` or `link` by id with no version does not conflict because another writer did it, or part of it, first: only what is left is written. When the plan would now do something else than its preview, `fresh_plan` shows what.
- `not_supported`: `ops` held something that is not merge-safe. `legal_next` holds the exact `plan` call with the same ops.
- `locked`, `stale_generation`, `claim_expired`: a claim is in the way, see [claim](../mcp-tool/claim.md).
- `idempotency_key_reused`: the key belongs to another request. Use a new one.
- `invalid_argument`: both or neither of `plan_id` and `ops`, or `release_after` without `claim` on a plan made without one.
- `orient_required`, `read_only`, `not_permitted`: see [brief](../mcp-tool/brief.md) and your grants.

## Example

```
apply {"plan_id": "pl-7", "idempotency_key":"k-<new key>"}
apply {"ops": [{"op": "capture", "subject": "Shed light"}], "idempotency_key":"k-<new key>"}
```

## See also

- [plan](../mcp-tool/plan.md): make the plan first
- [claim](../mcp-tool/claim.md): hold items while you work
- [undo](../plan-op/undo.md): take a write back
- [history](../mcp-tool/history.md): see what was written
