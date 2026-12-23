---
id: close
kind: plan-op
summary: Finish an item as done, or as canceled with a resolution
spec_hash: ea99911bcb045f00
---

# close

Finishes an item. The kind picks the closed status that fits, and the item stops counting as open.

## What it needs

- `id`: the item. Or a `$handle` made earlier in the plan, with no version.
- `expected_version`: the `v` you read (see [update](../plan-op/update.md); `targets` and `where` work too).
- `resolution`: optional, up to 200 characters. `done` (the default), or for a canceled close `wont_do`, `duplicate` or `obsolete`. A resolution that names a done or canceled status of the kind, like `fixed` or `dropped`, picks that status.
- `status`: optional. A done or canceled status of the item's kind, like `wont_fix`. The common words map to the kind's own: `done` or `closed` is the kind's done status (`fixed` on a bug), `canceled` its canceled one.
- `note`: optional, 1 to 4000 characters, for a close of one item by `id`. It is added as a comment on the item in the same batch, for example the PR that finished it. `reason` is kept in the history instead. A `note` on a `$handle` made in the same plan is refused at `/ops/<n>/note` (the item has no id yet to comment on): close it, then comment. A close that moves the status too is one version, not two (for writes made from now on; older history keeps its versions).

An idea closes with `done` (status `promoted`) or `dropped`; a bug closes as `fixed` or `wont_fix`. A ticket that was waiting loses its `waiting_on`. Closing a question, even as dropped, also ends the waits its `ask` set on other tickets, unless another open question still blocks them; the row lists them under `knock_ons`, `still_waiting` and `kept` (set to wait by hand, so left as it is). An agent's close of a question is refused (`locked`) when it would change a ticket another session has claimed; the owner is never refused. A `duplicate` close needs a `duplicates` link in the same plan.

## What comes back

A plan row with the final `resolution`, a `status` change when the close moves it, `open_children` (children stay open, with a warning) and `unblocks`, the items that stop being blocked. After `apply`, the new version is in `items`.

## When it fails

- `illegal_state`: already closed.
- `too_many`: a close that moves the status writes two history records, so about 127 closes fit in one plan, or 84 with a `note` each (see [plan](../mcp-tool/plan.md)).
- `invalid_argument`: a resolution or status that does not fit the kind. The fix lists the ones that do.
- A rule can refuse (for example a `duplicate` with no link); the refusal lists its ids in `rules`.
- `conflict`, `version_required`, `not_found`, `locked`: as for `update`.

## Example

```
{"op":"close","id":"FT-5","expected_version":"v:4"}
```

Canceled on purpose:

```
{"op":"close","id":"FT-5","expected_version":"v:4","resolution":"wont_do","reason":"the old sensor is being replaced"}
```

An item made in the same plan, no version:

```
{"op":"close","id":"$t","resolution":"done"}
```

## See also

- [reopen](../plan-op/reopen.md): open it again
- [update](../plan-op/update.md): version rules
- [bug](../item-kind/bug.md): its closing statuses
