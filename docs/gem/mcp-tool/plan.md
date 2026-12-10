---
id: plan
kind: mcp-tool
summary: Plan a batch of changes (preview, nothing is written)
spec_hash: 081b00bf12fbd3fc
---

# plan

Checks a batch of changes without making any, and returns a plan id to apply. Items are changed with the item ops; devices with `{"op": "device", "device": ..., "action": ..., "args": ..., "why": ...}`.

```
plan {"ops": [{"op": "device", "device": "nuc", "action": "host.service.restart",
               "args": {"unit": "ssh.service"}, "why": "it hung"}]}
```

A device op is judged by its own scope (`devices:write` for writes), previewed, and flagged when risky (R2: may interrupt the device). Secret changes (R3) and shell commands are refused here. Plans expire, belong to the agent that made them, and are used once.

Op shapes that are easy to get wrong: `create` takes `kind` and `fields`; `update` takes `id`, `expected_version` and `set`; `link` takes `from`, `type` and `to`; an op on many items takes `where` with a `filter` (and `"all": true` to select everything) instead of `id`. The description carries one short example of each.

Preview size: in `preview` rows, a changed text field longer than 120 characters (or a string that grew past it) is shown compactly: `from_len`, `to_len`, and for a pure append `appended` (the new tail), for an insert `at` and `insert`, otherwise `at` with `before` and `after` (the changed span plus 40 characters of context each side). Short fields keep `from` and `to`. Pass `"preview":"full"` to get every `from` and `to` in full (accepted by the plan schema but deliberately not described there, to save tool tokens). Display only: the `digest`, the plan and what `apply` writes are the same either way.

Bulk previews (FT-441): a plan with more than 12 preview rows shows only the rows that change or warn; `no_change` rows without a warning are dropped, a bulk row keeps its `count` but not its per-item map, and `preview_omitted.no_change_rows` says how many rows were left out. `counts` always has every op. `"preview":"full"` lists every row. `apply` already lists only the items it wrote.

Problem numbers (FT-401): a `too_many` problem carries `limit` and `got`; a version `conflict` problem carries `have` (the item's version) and `expected` (the version sent), as numbers beside the message. Error paths (FT-359): a problem in a `for_each` op's op points at `/ops/n/template/...` (once, however many values hit it); a refused `answer` write points at the key sent (`/ops/n/set/answer`, `/fields/answer`, or `/unset`). An unknown op lists `add_category` with the other op names.

`session` (optional, every tool): pass the session handle a `brief` gave you on every call. Write calls made with a good handle are stamped with it in the item history; a handle that is not yours, or unknown, is ignored. A caller that sends none is served exactly as before. `get {"ids":["@sessions"]}` lists the live sessions.

Freshness gate: `plan` is gated once the planner has run, on the items the plan reads or writes; a refused plan returns no `plan_id`, and a good one remembers its targets so `apply` gates on the same items. Where the server runs the gate in `enforce`, a call without a good `session`, with a session that has not briefed for `stale_after_min` minutes or is `stale_after_events` events behind, or that touches an item with an unacknowledged safety retraction, is refused with `orient_required` and nothing is written; the refusal carries a briefing that counts as your orient, so retry once with the `session` it names (a safety retraction needs `brief` with `reconcile.ack` first). In `warn` (the default) the write goes through and the footer says `gate:warn(<reasons>)`; in `off` nothing is checked. Humans, read-only connections and `exempt_agents` are never gated.

Every result of every tool ends with a separate last text block, the drift footer, for example `DISC:1254 · session:1250 · retractions:0 · safe:yes` (head marker, your session's cursor or `none`, open retractions, health). It grows only when relevant (`drift:`, `ack:`, `gate:`, `call brief`) and is at most 160 characters; humans and read-only callers, who never get sessions, are not told `call brief`; `structured_content` is unchanged.

Detail kept off the tool description to fit the token budget: `where` selects items in place of `id` (for example `{"op":"close","where":{"filter":{...}}}`); `{"op":"create","kind":"task","fields":{...},"as":"$e1"}` names the new item `$e1` for later ops; the plan id is single use and expires; update, move, close and unlink need `expected_version` from a read (a later op on an item this plan already wrote may leave it out; the first op's version guards the item), while tag, untag and link do not; a device op goes alone (see `@devices`).

Preview ids: each create row in `preview` has `would_assign` (for example `FT-41`) with `advisory: true`: the id it would get if applied now. Another writer may take it first; `apply` re-checks and, if any moved, lists them in `data.would_assign_moved` as `{was, now}`.

Per-op `reason`: every op may carry `"reason":"why"` (1 to 500 characters), kept in the item's history next to the change. Inline `apply` (no plan) takes it on capture and create too. Example: `{"op":"update","id":"FT-5","expected_version":"v:2","set":{"status":"doing"},"reason":"started the bench test"}`. The importer sets `import: <source path>` on its ops.

Limits: one plan may hold at most 50 creates and 100 links (captures and merge-safe creates count only against the 200-op limit). Past either, the plan is refused with one problem at `/ops` carrying `limit: {creates: 50, links: 100}` and `got: {creates: n, links: m}`; its fix says to split the batch.

Link example: `{"op":"link","from":"FT-5","type":"blocks","to":"FT-6"}`.

Limits and in-plan versions (FT-404, FT-405): at most 50 creates and 100 links per plan. Only `capture` ops (and merge-safe readings) are left out of the create count; a plain `create` counts, even one shaped like a capture (a task with only subject, body, tags and parent). When a plan sends a version an item has not reached after an earlier op of the same plan wrote it (for example after a `tag` op, which takes no version), the refusal says "an earlier op in this plan writes FT-n" and what version to send, instead of blaming another writer; a real stale version still names who changed it and shows the range of versions since, never a backwards one. A stale plan's refusal has the same `conflict` shape as `apply` (see apply: write-result/0.2).

`for_each` repeats one template per value, with `{i}`, `{value}` and `{prev}` filled in; the full syntax is the resource `flynn://guide/syntax`.
