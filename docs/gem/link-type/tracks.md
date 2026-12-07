---
id: tracks
kind: link-type
summary: link type `tracks`
spec_hash: f762bd844a108371
---

# tracks

`tracks` links a step to what does its work: a ticket or epic (`FT-n`), a Codex article (`CDX-n`, once Codex lands) or an asset (`AS-n`). Only a step may track (rule PJ-003).

A tracked ticket or epic counts: the step is done when it is closed as done; closed as won't do, duplicate or obsolete it is dropped and leaves the progress sums. Anything else is shown on the step and in the stage pop-up and never counted.

Add and remove it with `track` and `untrack`, or with the core `link` and `unlink` (`type: tracks`).

Why: done means closed in Sea, so progress is not typed twice.
