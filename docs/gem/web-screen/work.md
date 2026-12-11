---
id: work
kind: web-screen
summary: "Work: who is working on what, what waits on Flynn, blocked, next, due and overdue, per project (read only)"
spec_hash: 4ae8eb9efc16c19e
---

# work

Where are we, without opening Claude: `/work` (All screens, then Work). It is one index over the ledger, not a copy of it, and it only reads.

- **Working now:** each live hold with who has it (the agent and its session), the items it holds and how long the hold lasts. A hold's secret is never sent.
- **Waiting on Flynn:** the things only you can answer or decide.
- **Blocked:** what cannot start, with the open item it waits on. A blocker that is a private record is counted ("and 1 more blocker not shown here") and never named.
- **Next up:** what is ready to start, most urgent first, in the same order the agents' brief gives.
- **Overdue** and **Due soon:** with their dates.
- **Projects:** one card per open project, with how many of its steps are done and how many items of each group belong to it. Each row also names its project.

Every row shows its id, title, status, project and when it last changed, and is a link to its item page (`/i/FT-1`). A group with nothing in it says so. Titles are plain text only; a record whose title is private, and every person record, never appears here or in a count.

The page shows when the server read the ledger. If a refresh fails, the last answer stays and is marked stale with its real age; nothing is made up in its place.

Example: in the morning, open Work on the phone: one agent is holding the pump wiring job for another 20 minutes, two things wait on you, and one ticket is blocked on the wiring job.

Why: you should not have to remember which board or chat has the current status. The groups come from the same rules the agents' brief uses, so the Portal and Claude never disagree about what is ready or blocked.
