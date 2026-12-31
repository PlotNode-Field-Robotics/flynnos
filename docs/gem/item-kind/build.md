---
id: build
kind: item-kind
summary: A piece of software to make, with a done-when checklist, its repository and its pull requests
spec_hash: 6842cc9545cbf953
---

# build

A build (`FT-n`) is something new to make, with a finish line you can check: a feature, a tool, a package of code. Use it when the work will take pull requests. For a job with no code in it use a `task`, and for something that is broken use a `bug`.

## Fields

Besides the fields every ticket has, a build has three:

| Field | What goes in it |
|---|---|
| `repo` | The code project it belongs to, as a short name. |
| `acceptance` | A checklist of what must be true when it is done. Up to 30 entries, each `{"text":"...","done":false}` with text up to 200 characters. |
| `prs` | The pull requests, as a list of up to 20 short texts such as a number or a link. |

An entry may also carry `check` (how FlynnOS could tell: `merged`, `live`, `ci_green:<n>` or `kora_quiet:<kind>:<days>`, with `n` and `days` from 1 to 999), `due` (a date), `how` (`said`, `ran`, `seen` or `confirmed`) and `ref` (up to 200 characters). All four are optional.

The shared fields are `subject`* (one line, at most 80 characters), `status`, `category`, `tags`, `priority`, `body`, `origin_note`, `start`, `planned`, `due`, `waiting_on` and `known`. [task](../item-kind/task.md) explains each. Only `subject` is required.

`known` says how the outcome is known, as `{"how":"seen","ref":"..."}`: `how` is `said`, `ran`, `seen` or `confirmed`, and `ref` is optional.

## Example

```
{"op":"create","kind":"build","fields":{"subject":"Add the importer","repo":"flynnos","acceptance":[{"text":"Reads a sample file","done":false},{"text":"Refuses a broken file","done":false}]}}
```

## Why

A build is finished when its checks are, not when someone says so. Write the checks in `acceptance` before you start, and tick them as they come true. FlynnOS does not close a build for you when they are all ticked: you close it.

## See also

- [task](../item-kind/task.md): the fields every ticket has
- [bug](../item-kind/bug.md): something broken
- [epic](../item-kind/epic.md): a goal that holds several builds
- [close](../plan-op/close.md): how to finish a ticket

## Statuses

`backlog` and `todo` are not started. `doing` and `review` are work in progress. `waiting` has stopped. `done` and `canceled` are closed. FlynnOS does not insist on an order: a small build can go straight from `todo` to `done`. Finish a build with `close`, and `reopen` brings it back to the status it had before the close (`todo` when that was `waiting`), or to the open status you name.

### backlog
<!-- gem: status/build.backlog | 84d9cc8e2e8a02d2 -->

Wanted, but not planned yet. A new build starts here. Next: write the `acceptance` checks, then move it to `todo`.

### todo
<!-- gem: status/build.todo | ae8225c52c7fc358 -->

Planned, and nobody has started it. A reopened build that was waiting before the close comes back here.

### doing
<!-- gem: status/build.doing | 13551bf6fdec0606 -->

Someone is writing it now. Put its pull requests in `prs` as they open.

### review
<!-- gem: status/build.review | 4705b55d1d2c29be -->

The code is written and is being checked. It still counts as work in progress: the build is open until the checks pass and the change is merged.

### waiting
<!-- gem: status/build.waiting | 2b4eab6a9fb90902 -->

The build is stuck on something that is not code, such as an answer from Flynn, a decision or hardware. Name it in `waiting_on`; with it empty FlynnOS refuses the change (rule `TK-002`). Use `owner` when only Flynn can unblock it: the build then shows in the lane that needs him, unless its `start` is still ahead (he put it off until then), or it only waits on an asked question, which is then the thing listed.

```
{"op":"update","id":"FT-52","expected_version":"v:5","set":{"status":"waiting","waiting_on":"owner"}}
```

If it only waits for another ticket to finish, add a `blocks` link from that ticket instead.

### done
<!-- gem: status/build.done | 5b693b09b394f1f6 -->

It is made and the checks pass, and the build is closed. Use `close`, not `update`:

```
{"op":"close","id":"FT-52","expected_version":"v:7","reason":"merged in the importer pull request"}
```

### canceled
<!-- gem: status/build.canceled | 5e6c89eb4a6a8851 -->

Closed on purpose without making it. Say why with `resolution`: `wont_do`, `duplicate` or `obsolete`. A `duplicate` also needs a `duplicates` link to the build it repeats, in the same plan (rule `TK-006`).

```
{"op":"close","id":"FT-52","expected_version":"v:7","resolution":"obsolete","reason":"replaced by a library"}
```
