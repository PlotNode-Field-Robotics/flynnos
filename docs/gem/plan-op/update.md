---
id: update
kind: plan-op
summary: Change, clear or add to fields of one existing item
spec_hash: 538757734769ac0c
---

# update

Changes fields of one item you have read. It needs the version you read, so it cannot overwrite what someone else wrote since.

## What it needs

- `id`: the item, like `FT-5`. Or a `$handle` made earlier in the same plan: then send no version, and the item may not be closed yet in that plan.
- `expected_version`: the `v` you read, like `v:2`. Required for an item that exists. If an earlier op of the same plan already wrote the item, you may leave it out; if you send one it must be the version you read or the version after the earlier ops.
- `set`: field names and new values. A `null` clears an optional field. `set.kind` changes the kind of the item, within the same id prefix, and needs the new kind's required fields in the same update.
- `unset`: a list of field names to clear. A required field cannot be cleared, and a name may not be in both `set` and `unset`.
- `append_body`: text added to the end of the body after a newline. Not with `set.body` or an unset body, and not for a `$handle`.
- `reason`: optional, up to 500 characters, kept with the change in history. Any op takes it.
- `note`: optional, 1 to 4000 characters, for an update of one item by `id`. It is added as a comment on the item in the same batch.

Give at least one of `set`, `unset` or `append_body`.

A common status word in `set.status` maps to the kind's own: `todo`, `doing` (or `in_progress`, `active`), `done` (or `closed`), `blocked` (or `waiting`). On a bug `doing` becomes `fixing`, and the preview row carries `mapped`, like `status doing → fixing for a bug`. A word that still does not fit is refused, and the message lists the kind's statuses. Every problem with the fields comes back in one answer.

Moving a ticket off a waiting status also clears `waiting_on`, unless the same update sets or unsets it, also when a kind change is what moves it. An update takes the same short forms as `create`: checklist lines as plain strings, and `owner/name` for a repository. `set.body` replaces the whole body: if the new body is under half the old length the preview carries a `body_shrinks` warning, so use `append_body` to add text.

**Many items at once.** Instead of `id` and `expected_version`, give `targets` (an object of id to version, like `{"FT-12":"v:3"}`) or `where` (a `find`-style filter: `kinds`, `state`, `filter`, `text`, and `ids`, a list of known ids like `["FT-12","FT-13"]`). One op may reach 200 items. Every id in `ids` must be picked, or the op is refused `not_found` naming the ones left out (a closed one needs `"state":"any"`). `where` does not always pick what the same `find` shows, so read the preview: `due`, `start` and `planned` compare as the stored text, where `find` compares instants, so a `where` on which the two readings pick different items is refused and nothing changes (run `find` with the same filter and give the items you mean as `targets`); a bound `find` would refuse as a date is refused here too; `text` does not search comments, links or file names; `created_by`, `updated_by`, `prov`, the children counts, `touched` and `unseen` cannot be filtered on; and an item that is done only by its status is still open. An empty object in the filter (`{"status":{}}`) is refused, and so is an empty or blank text (`""`, `" "`) with `contains`, `gt`, `gte` or `ne`; `link`, `linked_from` and `pr` still take `{}`, meaning the item has such a link. Some conditions are left as they are although they can pick nearly everything without `"all":true`: `{"exists":false}` on a field no item in scope has, `ne` with a value nothing holds, and ones that are always true such as `closed:false` or `id:{"exists":true}`. A `where` that matches every item needs `"all":true`, and one that matches none is refused `not_found`. `move`, `unlink`, `close`, `reopen`, `void`, `tag` and `untag` take `targets` and `where` the same way. Open items are the default for `where`; `reopen` looks at closed ones. Two `where` selections of the same `void`, `close` or `reopen` (same arguments) in one plan may overlap: an item both pick is done once.

## What comes back

`plan` gives a preview row per item: `from_version` and `changes`, each with `field`, `from` and `to` (secret values show as a mask). A kind change also shows the `kind` and the fields moved aside. If the op changes nothing the row says `no_change` and a warning says so. After `apply`, the item's new version is in `items`.

## When it fails

- `version_required`: no `expected_version`. Read the item with `get` and send its `v`.
- `conflict`: the item changed since you read it, in a field this op also touches. The refusal names who changed what; read it again. If only other fields changed, the plan goes ahead and lists the item under `replanned`.
- `not_found`: no such item, or it was voided.
- `illegal_state`: the item is closed. Use `reopen` first. An update with only `append_body` needs no reopen: the note is added and the item stays closed.
- `locked`: another session claimed the item. Wait, or `comment`. `stale_generation` means your own claim was superseded: claim again.
- `invalid_argument`: an unknown field, a wrong type, an empty update, or a required field cleared.
- A rule can refuse a change as well, and the refusal lists its ids in `rules`.

## Example

```
{"op":"update","id":"FT-5","expected_version":"v:2","set":{"status":"doing"},"reason":"started"}
```

Add to the body without rewriting it:

```
{"op":"update","id":"FT-5","expected_version":"v:3","append_body":"Cause found."}
```

`apply` takes one such update of one existing item with no plan (not a kind change). Everything else goes through `plan`, then `apply`.

## See also

- [close](../plan-op/close.md): finish an item
- [tag](../plan-op/tag.md): change tags with no version
- [plan](../mcp-tool/plan.md): preview a batch
- [apply](../mcp-tool/apply.md): write it
