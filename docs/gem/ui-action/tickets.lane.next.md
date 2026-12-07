---
id: tickets.lane.next
kind: ui-action
summary: Focus the lane to the right (action tickets.lane.next)
group: move
spec_hash: 17e1566f2af6ba9a
---

# tickets.lane.next

In lanes view: focuses the lane to the right (at the last lane it says so). In the list view: shows the ticket (a narrow pane shows one thing at a time; in a wide pane the ticket is already beside the list, so nothing changes).

Example: Press `l` or the right arrow while the Tickets pane is focused (elsewhere `l` still focuses Logs).

Why: h and l move sideways, like vim; this panel-scoped `l` is a deliberate override of the global one.
