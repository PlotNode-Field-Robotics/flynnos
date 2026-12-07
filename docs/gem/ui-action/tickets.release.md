---
id: tickets.release
kind: ui-action
summary: Release Claude's claim (owner) (action tickets.release)
group: finish
spec_hash: 043034addcca4470
---

# tickets.release

Releases the claim held on the ticket, at once (there is no preview or confirmation). Your own claim releases. Releasing someone else's claim, such as Claude's, is an owner power (F-032): PORTAL's ordinary human key is refused with `not_permitted` and the status line says so, until the session has owner proof.

Example: Press `R` on a ticket Claude has claimed: with owner proof the claim is released and shows in the ticket's history; without it the status line says the release was not permitted.

Why: A stuck claim blocks everyone else's writes; the owner can free it, and the server decides who is the owner, never the screen.
