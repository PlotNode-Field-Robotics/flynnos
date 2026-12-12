---
id: link
kind: plan-op
summary: plan/apply op `link`
spec_hash: 309cd4af28d9dbf1
---

# link

Says how two items relate: "FT-1 blocks FT-2". A link is its own record (`LK-n`), stored once and read from both ends, so it changes neither item's version and takes none.

Examples:

- `{"op":"link","from":"FT-1","type":"blocks","to":"FT-2"}`. "FT-1 is blocked by FT-2" is the same type with the ends swapped: `from` FT-2, `to` FT-1.
- `{"op":"link","from":"FT-8","type":"fixes","to":"FT-5"}`: FT-8 is the work that repairs FT-5. It is a plain relation: closing FT-8 does not close FT-5.
- To something outside, with a note: `{"op":"link","from":"CDX-3","type":"references","to":"url:https://example.test/manual","note":"page 12","anchor":{"page":12}}`. An anchor goes on `references` only.

The types a caller writes: `blocks`, `relates`, `duplicates`, `fixes` (ticket to ticket, but `relates` joins any two items), `supersedes`, `sparked`, `references`, `about`, `in_project`, `scheduled_as`, and the roadmap's `needs` and `tracks`. The parent is set with `move`, a file with `attach`, and `instance_of` is the server's.

Refused: a loop of `blocks` (`cycle`), ends the type does not take, a closed `from`, and an item someone else has claimed. Asking for a link that is already there is not an error: the plan says `no_change` and nothing is written.

In the Portal this is **Add link** on a ticket's Links tab.

Why: links show what waits on what, and one record read from both ends can never disagree with itself.
