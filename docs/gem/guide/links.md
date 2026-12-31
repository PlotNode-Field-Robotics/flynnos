---
id: links
kind: guide
summary: How records point at each other: every link type, and the two that build a roadmap
spec_hash: 857a476ed89d49cf
---

# links

A link joins one record to another: `from`, a type, and `to`. Links are how FlynnOS knows that a stage waits for another stage, or that a step is done by a ticket. This page covers every type: the two the Projects model adds, `needs` and `tracks`, `follows`, which joins status updates, `corrects`, which marks what put a wrong statement right, and the ones any record can use. Make a link with `link` and remove it with `unlink`, or use the shortcut ops named below.

```
{"op":"link","from":"ST-3","type":"needs","to":"ST-1"}
```

## Link types

### needs
<!-- gem: link-type/needs | 4117e13dbdd6d6af -->

`needs` joins a stage to an earlier stage it cannot start before: `ST-3 needs ST-1`. A stage that is `ready` reads `waiting` until every stage it needs has the stored status `done`. A stage in any other status is not changed by it.

Add it with `depend` and remove it with `undepend`, or use `link` and `unlink` with `type` set to `needs`. Both ends must be stages of the same project (rule `PJ-002`), and only a stage may need. A loop is refused, with the code `cycle`, and that includes loops made by links in the same batch.

```
{"op":"depend","stage":"ST-3","on":"ST-1"}
```

### tracks
<!-- gem: link-type/tracks | f762bd844a108371 -->

`tracks` joins a step to what does its work: a ticket or epic (`FT-n`), a Codex article (`CDX-n`) or an asset (`AS-n`). Only a step may track, and never itself (rule `PJ-003`).

A tracked ticket or epic counts. The step is finished when every one it tracks is closed. If all of them were closed as won't do, duplicate or obsolete, the step is dropped and leaves the progress sums. An article or an asset is shown on the step and never counted.

Add it with `track` and remove it with `untrack`, or use `link` and `unlink` with `type` set to `tracks`. `track` can carry a `note`.

```
{"op":"track","step":"SP-3","item":"FT-87"}
```

### follows
<!-- gem: link-type/follows | 4829308bc2280311 -->

`follows` joins a status update to the one it comes after: `SU-7 follows SU-6`. From the far end it reads `followed by`. Saving a status update makes it from the words "Follows SU-n" in its text.

### corrects
<!-- gem: link-type/corrects | 7dad5067a42b96a5 -->

`corrects` joins what puts a statement right to what said it wrong: `SU-9 corrects SU-7`. Any item may correct any other item. From the far end it reads `corrected by`. The link changes neither item and closes nothing. Links join items only, so a comment cannot be either end.

```
{"op":"link","from":"SU-9","type":"corrects","to":"SU-7"}
```

### parent
<!-- gem: link-type/parent | bd9cc411715aebfe -->

`parent` puts one record under another of the same sort: a ticket under an epic, an asset under an asset, a place under a place. A record has one parent at most, and loops are refused. It is not made with `link`: give `parent` when you create the record, or change it with `move`.

### blocks
<!-- gem: link-type/blocks | 290f40749737bec0 -->

`blocks` says one ticket must finish before another can start: `FT-1 blocks FT-2`. Seen from FT-2 it reads "blocked by". While the first is open, the second is not ready. A closed ticket holds nothing back, and a loop is refused with the code `cycle`.

### relates
<!-- gem: link-type/relates | 288969c9784137fd -->

`relates` is the loose tie for two records that belong together, with no order and no effect. It reads the same from both ends and is stored once, so linking them the other way round adds nothing.

### duplicates
<!-- gem: link-type/duplicates | 07ed5cf5c3131289 -->

`duplicates` points from a repeated ticket to the one it repeats. You cannot close a ticket as a duplicate without it: put the link and the `close` in the same plan.

### fixes
<!-- gem: link-type/fixes | 5bc0fdd99de320f3 -->

`fixes` points from the ticket that does a repair to the ticket it repairs. It records the fact and nothing more: closing the fix leaves the other ticket open until you close it.

### supersedes
<!-- gem: link-type/supersedes | 8b7b09d0aa27f985 -->

`supersedes` says a newer record replaces an older one of the same sort, such as a new decision that replaces an earlier one. The older record is kept, and reads "superseded by".

### sparked
<!-- gem: link-type/sparked | 5ea2e61a3e8573ff -->

`sparked` records where a ticket or idea came from: it points from the source, such as a note or a decision, to the ticket. It can carry an `anchor`, such as the line of the note the ticket was made from.

### references
<!-- gem: link-type/references | 0bafd4b0e5663746 -->

`references` points from a record to something it cites: another record, a web page, a GitHub issue or an uploaded file. An `anchor` can name the page number or the quoted words.

### about
<!-- gem: link-type/about | 9ae1152535a57b40 -->

`about` says what a record concerns. A ticket or a repeating series is about an asset or a place, which then lists it. A note or a handoff may be about anything. A maintenance ticket must be about at least one asset.

### in_project
<!-- gem: link-type/in_project | 4dc70d8a17c54918 -->

`in_project` puts a ticket in a project, and the project reads it as "holds". A ticket is in one project at most: to move it, unlink the old one in the same plan.

### instance_of
<!-- gem: link-type/instance_of | 6174afc94abb52ea -->

`instance_of` ties a copy that FlynnOS made from a repeating series back to that series. Only the server writes it, so `link` refuses it.

### scheduled_as
<!-- gem: link-type/scheduled_as | 7a7eb8ede075e11c -->

`scheduled_as` is reserved for tying a ticket to a calendar event or reminder. The calendar part of FlynnOS is not built, so there is nothing to point it at yet.

### attachment
<!-- gem: link-type/attachment | 338a67c978f3f285 -->

`attachment` ties an uploaded file to a record, with its filename and an optional caption. Add one with `attach` and remove it with `detach`.

## See also

- [link](../plan-op/link.md): add any link
- [move](../plan-op/move.md): set a parent
- [attach](../plan-op/attach.md): link a file
- [unlink](../plan-op/unlink.md): remove one
- [stage](../item-kind/stage.md): what `needs` joins
- [step](../item-kind/step.md): what `tracks` starts from
- [depend](../plan-op/depend.md): make a stage need another
- [track](../plan-op/track.md): tie a step to a ticket
