---
id: links
kind: guide
summary: How records point at each other, and the two links that build a roadmap
spec_hash: 857a476ed89d49cf
---

# links

A link joins one record to another: `from`, a type, and `to`. Links are how FlynnOS knows that a stage waits for another stage, or that a step is done by a ticket. This page covers the two link types the Projects model adds, `needs` and `tracks`, then `follows`, which joins status updates, and `corrects`, which marks what put a wrong statement right. Make any link with `link` and remove it with `unlink`, or use the shortcut ops named below.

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

`corrects` joins what puts a statement right to what said it wrong: `SU-9 corrects SU-7`. Any item may correct any other item. From the far end it reads `corrected by`. The link changes neither item and closes nothing. Links join items only, so a comment cannot be either end.

```
{"op":"link","from":"SU-9","type":"corrects","to":"SU-7"}
```

## See also

- [link](../plan-op/link.md): add any link
- [unlink](../plan-op/unlink.md): remove one
- [stage](../item-kind/stage.md): what `needs` joins
- [step](../item-kind/step.md): what `tracks` starts from
- [depend](../plan-op/depend.md): make a stage need another
- [track](../plan-op/track.md): tie a step to a ticket
