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

## How "done" is known

A `done` close of a ticket writes `known`, so a later reader can tell a claim from a checked result.

| `how` | Means | Who writes it |
|---|---|---|
| `said` | an agent says so | the close, for an agent |
| `ran` | a check FlynnOS ran passed | FlynnOS |
| `seen` | a watcher saw the result | FlynnOS |
| `confirmed` | Flynn says so | Flynn: his own done close writes it |

- To name what shows it, set `known` (`{"how":"said","ref":"PR#12"}`) in an [update](../plan-op/update.md) before the close, in the same plan. The `ref` is kept.
- An agent's update that types another word, on `known` or on an acceptance line, is refused (rule TK-019, approved by Flynn 2026-12-30). On a ticket being created it is only a warning (rule TK-020), and the close writes `said` (`how_is_the_servers`, also when one plan creates and closes it).
- What FlynnOS wrote is kept by the close. After a reopen it no longer counts: the next close starts again.
- The same holds for a ticked acceptance line: who ticked it is read from the history, and an agent's tick only says so.
- A close made before `known` existed reads as `unknown`. Nothing is filled in backwards.
- A canceled close writes nothing.

### Checks FlynnOS runs itself

An acceptance line with a `check` is looked at every five minutes, from what PERISCOPE saved (`sextant.periscope_state`). When it holds, FlynnOS ticks the line and writes `how` and `ref`. Nothing from the ticket is run.

| `check` | Holds when | `how` |
|---|---|---|
| `merged` | a merged pull request names the ticket and no open one does; or the one in `ref` merged | `seen` |
| `live` | as `merged`, and the deployed build holds each merge | `seen` |
| `ci_green:<n>` | the newest `n` runs of main since the line was written all passed (on or after `due`) | `ran` |

`ci_green` holds only once PERISCOPE saves finished main runs (at most 20), and never for a repository it could not read. `kora_quiet` is not run. A check that does not hold writes nothing, and a closed ticket is not looked at.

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

## An untick

Unticking a checked line holds until something newer happens (a later merge or
run) or the line is ticked again.

## What stands

A reopen turns `confirmed` back to `said`; only Flynn's own close sets it
again. TK-019 also refuses an agent that creates a `confirmed` word, or that
changes `how`, `ref`, `check`, `done` or `due`, or removes, what FlynnOS or
Flynn wrote since the last reopen. A one-character typo fix in the text of a
`ran` or `seen` line is allowed and kept in history; a `confirmed` line takes
no text change.
