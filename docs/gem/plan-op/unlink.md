---
id: unlink
kind: plan-op
summary: plan/apply op `unlink`
spec_hash: 99ac161ed38b4c69
---

# unlink

Takes a link away. Both items stay as they are, and the history keeps that the link was there.

Examples:

- By its record: `{"op":"unlink","link":"LK-4"}`. `get` lists each link's `LK-n`. This also clears a dangling link, one whose other end was voided.
- By its ends: `{"op":"unlink","id":"FT-1","type":"blocks","to":"FT-2"}`. `id` is the end the link starts at; for `relates` either end will do.

No version is needed: a link is never changed, only added or removed. A link someone else removed first is refused `conflict`. A rule may need the link to stay (a maintenance ticket keeps one `about` link to an asset); then the refusal says so. To take an item out of its parent use `move` with `"parent":null`, and for a file use `detach`.

In the Portal this is the **✕** beside a link on a ticket's Links tab.

Why: a wrong link is worse than none, so taking one off is one small step that can be undone.
