---
id: apply
kind: mcp-tool
summary: Apply a plan (all or nothing)
spec_hash: 8feef9725aa623da
text_unchanged: description punctuation fix only; apply.md already documents the one-call update
---

# apply

Runs a plan made by `plan`, once, under an idempotency key.

```
apply {"plan_id": "pl-7", "key": "restart-ssh-1"}
```

Device ops run one at a time in order and stop at the first failure. Each write takes the device's hold, records an intent and an outcome in the ledger (arguments masked, secrets never stored), saves a snapshot first, and respects the op's rate limit. Reads leave no record. If an op times out the device stays held until the hold's time is up, since the job may still be running. Scopes are checked again at apply.

`claim` and `release_after` (optional): `release_after: true` with `claim {"id":"cl-3","token":"..."}` releases that claim once the apply has gone through, so a claimed edit is claim, `plan` (with the claim), then one `apply` with `release_after`. The result says `data.released`, or `data.released.failed` with a `release` call to make if the release did not land (the edit is committed either way); retrying the apply with the same key finishes the release. `release_after` without `claim` is refused before anything is written. `claim` alone does nothing: the plan already carries the claim.

An `apply` with ops that are not merge-safe (for example a `create`) is refused as `not_supported`; its `legal_next` holds the exact `plan` call with the same ops, so send that, then `apply` the `plan_id`.

One guarded update in one call (FT-343): `apply {"ops":[{"op":"update","id":"FT-5","expected_version":"v:2","set":{"status":"doing"}}],"idempotency_key":"k-..."}` is planned and committed together. It qualifies only as exactly one `update` op with a string `id`, `expected_version` and an object `set`, and at most a `reason`. Every guard of plan then apply still runs, at planning and again under the writer lock: the version and per-field conflict check, claims and locks, the rules, and the sensitive-field checks. A stale version is the usual `conflict` result (with `replan` when it is safe). To update an item you hold a claim on, add `claim {"id":"cl-3","token":"..."}` (and `release_after`). Anything else (`unset`, `kind` in `set`, `where`, `targets`, a template, more than one op, no `expected_version`) is refused `not_supported`, and its `legal_next` holds the exact `plan` call.

Result shape `write-result/0.2` (FT-349), one copy of each fact. `mws` is the canonical write result: `shape`, `outcome`, `repeat`, `operation`, `applied_count`, `items` (each touched item with its new `version`), `changed`, `object` (one item), `read_with`. `data` holds only what `mws` does not: `created` (handle to id) and `created_ids` (both left out when empty), `ledger` (`receipt`, `first_seq`, `records`, and `head`, the first 12 hex characters of the chain hash; the full hash is `get {"ids":["@system"]}` field `ledger.head`), `receipt` (the write receipt, below), `warnings`, `replanned` and `undo` (the last two only when there is something to say). `data.touched` is gone (it was `mws.items` again). A refusal puts its sentence in `error.message` once (`mws` has `code`, not the message); the problems are in `error.problems` once. A `conflict` refusal carries `error.conflicts[]`, one row per stale op (`id`, `at`, `expected_version`, `changed_by`, `overlap` as `{field, by}`), and the item's `current_state` once per item, trimmed to the fields the ops wanted plus `id`, `kind`, `v` and `status` (an overlapping field's current value is there, not again in `overlap`); `mws.items` has each item's current `version`, and `mws.read_with` is the `get` of the full items. `error.legal_next`, `error.replan` and `error.replan_note` are as before. Replaced by 0.2: `mws.message` (use `error.message`), `mws.conflict` and its `current_state`, `mws.items` rows of a refusal's problems (use `error.problems`), `conflicts[].current_version` (use `mws.items[].version` or `current_state.v`), and `data.steps` of a device apply (use `mws.steps`).

Integer arguments sent as a string of plain digits (`"1500"`) are read as numbers, on every tool; anything else is refused naming the argument and saying "a number".

If an id the plan showed in a create row's `would_assign` was taken by another writer first, the result lists it in `data.would_assign_moved` as `{was, now}`; use `now` and `created_ids`, not the preview id.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `apply` is gated, on the plan's items (or the ids named in inline ops). An `apply` of only `mark_seen` or read-only device ops is not a write to items and is never gated. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written (the message starts "Call brief first (session missing or stale); the briefing is embedded below."); the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

## Write receipt (FT-204)

Every write result (`apply`, `comment`, `claim`, `release`, `upload`, and the Portal command route) has `data.receipt`, which says where the write sits on the chain: `seq_first` and `seq_last` (the batch's records, the seal last), `record_hash` (the full 64 hex characters of the chain hash of the record at `seq_last`), `tree_size` (`seq_last + 1`, the smallest custody tree that holds the write) and `checkpoint`. `checkpoint` is `null` until a signed checkpoint covers the write, then `{size, origin, path}` of the newest one. The older `ledger` block is unchanged. A replay (same key) returns the same block as the first answer. The Portal command route keeps `receipt` as the journal number (`rc-N`, a string) and puts the block in `proof`.

To prove inclusion later: a custody checkpoint is an RFC 6962 Merkle tree with one leaf per record in `seq` order, numbered from 0, whose leaf data is the record's chain hash as 32 raw bytes. So the leaf index of the write's last record is `seq_last`, its leaf hash is `SHA-256(0x00 || raw record_hash)`, and a client checks an RFC 6962 audit path for that leaf index in a checkpoint of size `N >= tree_size` against the signed root. Earlier records of the batch use their own `seq` as the leaf index.
