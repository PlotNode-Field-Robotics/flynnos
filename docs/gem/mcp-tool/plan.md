---
id: plan
kind: mcp-tool
summary: Plan a batch of changes (preview, nothing is written)
spec_hash: dfb2dad26d6efb56
---

# plan

Writes: nothing, it only reads

Checks a batch of changes without making any and shows what they would do. If the batch is good it returns a `plan_id` for `apply`. Write changes this way unless they are merge-safe enough to go straight to `apply`.

## What it needs

- `ops` (required): 1 to 200 operation objects. Each has an `op` and its own arguments, see the page of each op, for example [create](../plan-op/create.md), [update](../plan-op/update.md), [link](../plan-op/link.md), [close](../plan-op/close.md) and [for_each](../plan-op/for_each.md). An op that acts on existing items may take `where` with a `filter` instead of `id`. Any op may carry `reason`, 1 to 500 characters, kept in the item's history. `comment` ops may ride beside the others and are written in the same batch; a `close` or `update` of one item may carry `note`, a comment on it.
- `claim`: `{"id":"cl-3","token":"..."}`, the claim you hold on the items. Needed only when they are claimed.
- `preview`: `"brief"` returns one row per change without bodies, notes or field values, for a big batch. A create shows `kind`, `subject`, `handle` and `parent`, but no id yet and no status or tags. An update names the fields it sets under `changed`, not their new values, so not the new status or tags (a change of `kind` shows `kind` and `status`, from and to). A close or reopen shows `status` from and to when it changes, a move `from_parent` and `to_parent`, `tag` and `untag` what they `add` and `remove`, a link `from`, `type` and `to`. A status word taken as the kind's own still shows under `mapped`. A row with warnings carries their codes; `warnings` and `counts` stay whole. `"full"` shows every `from` and `to` in full. Without either, a changed text longer than 120 characters is shown as lengths and the changed span.
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `plan` is gated by the freshness gate once its planner has run.

Versions: `update`, `move`, `close`, `reopen`, `void` and `unlink` need `expected_version`, the `v` from a read. `tag`, `untag` and `link` do not. A later op on an item an earlier op of the same plan wrote may leave it out. A plan holds at most 200 ops, of which at most 50 creates and 100 links (the description says so too); `capture` ops count only against the 200. Every size refusal names all three limits, so a big import learns its batch size from the first one.

`create` and `capture` take an item's fields at the top level or in a `fields` object; a common status word (`doing`, `done`, `blocked`) maps to the kind's own, and the preview row shows it under `mapped`. A `priority` or `severity` of `medium` is taken as `normal` and shown the same way. Each field's type, limits and enum values are in `get @kinds`.

To link things made in one plan, name a create with `as` (`"$a"`: a `$`, a letter, then letters, digits or `_`). That handle is then a child's `parent` or a link's `from` or `to`: `{"op":"create","kind":"epic","as":"$e","subject":"..."}`, `{"op":"create","kind":"task","parent":"$e","as":"$t","subject":"..."}`, `{"op":"link","from":"$t","type":"relates","to":"FT-5"}`.

A new asset is one op, [add_asset](../plan-op/add_asset.md), which `apply` also takes with no plan; a plain `create` of an asset warns an agent of it.

A device op, `{"op":"device",...}`, goes alone in its plan, see [device](../plan-op/device.md).

Kora scoring ops go alone in their plan too: [kora_score](../plan-op/kora_score.md) marks her suggestions right, wrong, noise or missed, one or many, and [kora_miss](../plan-op/kora_miss.md) records a miss she never saw. The plan says how many rows each covers; its `plan_id` looks like `pl-k3` and `apply` stores the marks as an agent's.

To put a question to Flynn, use [ask](../plan-op/ask.md): `{"op":"ask","subject":"...","choices":[...],"on":["FT-5"]}`. `on` takes one id or a list. The question shows under `needs_flynn`, takes the category and parent of the first ticket in `on`, and each ticket in `on` waits on the owner; the preview names a `waiting_on` it replaces as `waiting_on_was`.

## What comes back

`plan_id` (like `pl-7`), `expires_in_s` (600), `counts`, `preview` (one row per change; a create row has `would_assign`, the id it would get, only advisory) and `next_call`, the exact `apply` call to make. `warnings`, `reads` (each item read with its `v`) and `replanned` come only when they hold something. With more than 12 rows, rows that change nothing are dropped and `preview_omitted` says how many, and the rows of a `where` or `targets` op that differ only by item become one: the op's `bulk` row carries them as `each` (the row) and `ids` (the items).

The plan belongs to you, is used once, and is held in memory: it is gone after it expires or the server restarts. Nothing is written.

## When it fails

Nothing is written and no `plan_id` is returned. `error.problems` lists every problem with its `path` and a fix, all of them in one answer (a subject that is too long and a bad status come back together). A status that is still wrong lists the kind's statuses.

- `invalid_argument`: a bad op or argument. A problem inside `for_each` points at `/ops/n/template/...`. An unknown op says which names exist. An `expected_version` the item has not reached yet is this code too, naming the item's `v`: nobody else wrote it.
- `conflict`: an `expected_version` is stale. `error.conflicts` says who changed what. Read the item again and plan again.
- `version_required`: a version is missing. The fix names the version to send.
- `locked`, `claim_not_found`, `stale_generation`: someone holds the item or your claim is old. See [claim](../mcp-tool/claim.md).
- `too_many`: over 50 creates or 100 links, over 200 items in one `where` or `targets`, or over 254 history records. An op can write more than one record: a close or reopen that also sets the status writes two, a `note` or a link one more, so about 127 closes fit in one plan, or 84 with notes. The problem has `limit` and `got`; for records also `ops_per_plan`, how many ops fit, and for a lone `where` a ready `split`. Split the batch.
- `orient_required`: only in `enforce` mode, call `brief` and retry.
- `not_found`: an id in an op does not exist.
- `not_permitted`: the connection has no agent name, or a narrow door does not allow `plan`.

When the refused `ops` are more than about 600 bytes, `error.draft` (`id`, `ops` as a count, `expires_in_s`) says they are kept, and `legal_next` holds the call that sends only the corrections: one operation named `fix_draft`, alone in `ops`, with `draft` (the id) and `edits`. An edit is `{"at":"/ops/3/fields","set":{...}}` or `{"at":...,"unset":["key"]}`, `{"at":"/ops/3","drop":true}`, or `{"add":{op},"at":"/ops/3"}` (before that op; without `at`, at the end). Every `at` counts the ops as they were refused. In a `for_each`, edit `/ops/n/template/...` or set `values`. Send `claim` and `preview` again. The full ops then pass every check as if sent whole, and it is still all or nothing. A draft lives 10 minutes in memory, only for the session that sent it (4 per agent); a successful plan or a newer draft of it replaces it, a bad edit changes nothing, and `plan_not_found` means send the full ops.

A problem a `where` or `targets` op hits on many items in the same words is listed once, with the other items under `same_for` and the total in `count`.

## Example

```
plan {"ops": [{"op": "update", "id": "FT-5", "expected_version": "v:2", "set": {"status": "doing"}, "reason": "started the bench test"}, {"op": "link", "from": "FT-5", "type": "blocks", "to": "FT-6"}]}
```

## See also

- [apply](../mcp-tool/apply.md): commit the plan
- [claim](../mcp-tool/claim.md): hold items while you work
- [get](../mcp-tool/get.md): read the `v` to send as `expected_version`
