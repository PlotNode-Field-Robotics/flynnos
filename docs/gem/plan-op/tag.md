---
id: tag
kind: plan-op
summary: plan/apply op `tag`
spec_hash: 35656b5e03a2db20
---

# tag

Adds tags to an item, and can take some off in the same step. It needs no version, so it never clashes with other writers.

Examples:

- `{"op":"tag","id":"FT-5","tags":["shed","solar"]}`
- Add and remove together, with the names `history` shows: `{"op":"tag","id":"FT-5","add":["done-wiring"],"remove":["shed"]}`. `add` is the same list as `tags`, and `remove` is the same list as `untag`; send one spelling of each, not both. A tag op may only remove (`{"op":"tag","id":"FT-5","remove":["shed"]}`).
- Flynn pressing "Read this for me" on a photo in the Portal writes `{"op":"tag","id":"FT-5","tags":["read-me"]}`. Only a Portal person or the owner may add `read-me`; any agent's `tag`, `create`, `update` or kind change that adds it is refused `not_permitted`. The tag is the marker for Claude (find it with `find {"queries":[{"filter":{"tags":{"contains":"read-me"}}}]}`); take it off when done with `{"op":"untag","id":"FT-5","tags":["read-me"],"reason":"read the photo"}` (Flynn added it, so KR-001 asks for a reason).
- An item made earlier in the same plan: `{"op":"tag","id":"$t","tags":["shed"]}`.

Why: the words in the history of an item should work when you send them back.
