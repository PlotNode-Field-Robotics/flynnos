---
id: accept_handoff
kind: plan-op
summary: plan/apply op `accept_handoff` (records plugin)
spec_hash: 15074479a9e05dbf
---

# accept_handoff

Take over an open handoff: it becomes `accepted` and records the accepting session in `accepted_by`.

`{"op":"accept_handoff","id":"CP-7"}`

Only an open handoff can be accepted; an accepted one is refused with `illegal_state`. Nothing is deleted when a handoff is accepted or expires.

Why: the next session says "I have this" so two sessions do not carry the same work (F-060.4).
