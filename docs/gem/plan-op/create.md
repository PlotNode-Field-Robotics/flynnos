---
id: create
kind: plan-op
summary: Make a new item of any kind, optionally already closed, with a parent, links and a name for later ops
spec_hash: 26452fcad08ca2a4
---

# create

Makes a new item. It can also make it closed in the same step, so an issue that is already fixed takes one plan, not two.

## What it needs

- `kind`: the kind of record. `get @kinds` lists them with their fields.
- `fields`: the field values. The kind decides which are required (for a ticket, `subject`, at most 80 characters). Fields left out take the kind's defaults. A field may also sit at the top level of the op, as `capture` takes it; a field given in both places must have the same value, or the op is refused.
- `status`: a common word maps to the kind's own: `todo`, `doing` (or `in_progress`, `active`), `done` (or `closed`), `blocked` (or `waiting`). On a bug `doing` is `fixing`; the preview row says so under `mapped`, like `status doing → fixing for a bug`. A word that still does not fit is refused, and the message lists the kind's statuses.
- `parent`: optional. An item id or a `$handle`. The kind must be allowed under that parent, and the parent must not be closed.
- `links`: optional list of `{"type":"blocks","to":"FT-2"}`. `to` is an item id or a `$handle`.
- `as`: optional name for the new item, like `$t`, so later ops of the same plan can reach it (`update`, `close`, `tag`, `untag`, `attach`, `link`, or as `parent`). Start with `$` and a letter, then letters, digits or `_`.
- `resolution`: optional. A resolution, or a done or canceled status in `fields`, closes the item as it is made. The kind's own rules pick the status and resolution, as `close` does. `resolution` may sit beside `fields` or inside them.

A plan may hold at most 50 creates and 100 links.

## Work orders

A `handoff` that names a ticket in `item` is a work order: one assignment of that ticket to one session. The issuer sends `item`, `role` and `objective`, and may add `model`, `paths`, `devices` and `orders`. Before the plan reads it, the server fills what was left out:

- `remaining`: the ticket's acceptance lines; line `n` here is done-line `n`. A card holds 20: for a ticket with more, the order is refused (`invalid_argument`) unless the issuer sends `remaining` itself. A ticket with none gets one line saying the objective is the test.
- `established`: the ticket's version and status, its pull requests and their CI as last seen, and linked decisions.
- `constraints`: other orders and claims on the same ticket, files or devices, and the ids of the rules for the role.
- `receiver` (the role), `parent` (the session that issued it) and `cursor` (the ledger position).

The issuer may set only `item`, `role`, `objective`, `model`, `paths`, `devices`, `orders`, `remaining`, `established`, `constraints`, `receiver`, `worktree` and `branch`; any other field, in `fields`, at the top level or in a `for_each` template, is refused (`invalid_argument`).

A field the issuer sent is never changed. A ticket whose text is hidden gives no acceptance lines and no pull requests. A `handoff` with no `item` is not touched.

The apply that wrote an order answers `work_orders`: for each, its `id`, `item`, `overlap` and a `prompt` to hand the helper as it is. An overlap is a warning, never a refusal.

A retry with the same idempotency key replays, even if the ticket changed in between: the key is judged on the ops as sent.

## What comes back

`plan` gives a row with the `fields` (secret values masked), `parent`, `handle` and `would_assign`, the id it expects to give. That id is advisory: another writer may take it first. After `apply`, `created` maps each `$handle` to its id and `created_ids` lists every new id.

A warning `likely_duplicate` names an open item of the same kind, or an earlier create of the plan, that looks like the new one (similarity 0.6 or more). The subject's words are compared; when both have a body of 5 words or more, bodies that differ outweigh shared subject words (unless the subjects match or the bodies name the same files), and bodies that name the same files and mostly agree can find a reworded twin. It is only advice: check before you apply.

A bug created with the tag `security` and no `due` gets a `due` 48 hours out, and the plan warns `security_due_set`. Other kinds get no date. Tagging an existing ticket sets no date.

## When it fails

- `invalid_argument`: unknown `kind` (the fix lists the kinds), a field given twice with different values, a missing required field, a wrong type, a kind that cannot sit under that parent, a handle used twice, or `resolution` given twice.
- `illegal_state`: the parent is closed. Reopen it or choose another.
- `not_found`: a `parent` or link target does not exist.
- A bad link (loop, wrong ends) is refused with the link's own code, such as `cycle`.
- A rule can refuse the create; the refusal lists its ids in `rules`.

Every problem comes back in one answer: a subject over 80 characters and a bad status are both reported, not one after the other.

## Example

```
{"op":"create","kind":"task","as":"$t","fields":{"subject":"order brackets"}}
```

Already fixed, in one step:

```
{"op":"create","kind":"bug","fields":{"subject":"gauge read zero","status":"fixed"}}
```

A work order:

```
{"op":"create","kind":"handoff","item":"FT-11","role":"builder","objective":"Add the dry run","paths":["src/import/**"]}
```

Fields at the top level, with a common status word:

```
{"op":"create","kind":"bug","subject":"gauge reads zero","status":"doing"}
```

## See also

- [capture](../plan-op/capture.md): the cheap way to make an idea, with no plan
- [update](../plan-op/update.md): change it afterwards
- [link](../plan-op/link.md): relate two items
- [@kinds](../registry/kinds.md): every kind and its fields
