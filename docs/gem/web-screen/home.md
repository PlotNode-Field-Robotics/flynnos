---
id: home
kind: web-screen
summary: Home: greeting, what changed since you last looked, and the health strip
spec_hash: fdb74a212137d29e
---

# home

The first screen after sign-in, at `/`. It answers three questions at a glance: what changed since I last looked, what needs me, and is everything up. Every number and word comes from the server; a value nobody collected is left out and a part with nothing to show says why it is empty. No sample data, nothing that moves unless a real value moved.

Why: a dashboard that shows made-up data is worse than an empty one (RL-16).

## Greeting

"Good morning, afternoon or evening, Flynn. Welcome back to the Grid." Worked out in the browser from this device's clock when the page runs, never when the app is built: morning is 5:00 to 11:59, afternoon 12:00 to 16:59, evening the rest.

## Since you last looked

What changed since the one "caught up" mark, kept on the server so something seen on the phone is not news on the Mac. It is the same change history the `brief` tool reads, written for a person:

- Grouped by workstream (an item's category, else its kind), never by agent.
- Many small changes become one line per outcome: Shipped, Decided, Opened, Stuck, Updated, each with a count and a few titles.
- Claims and link records are bookkeeping and are left out. Your own changes are left out: they are not news to you.
- With no mark, it lists nothing and says so. It never invents activity.
- Buttons: Mark caught up (moves the mark to where the page was looking, never backwards), Look back a day, Look back a week (a look-back never moves the mark), and Back to since last caught up. Each is a visible button on a phone.

Below it: Needs you (the questions and tasks waiting on you, from the tickets plugin's own list) and Open loops (what is still owed). Both are the state now, whatever the mark is.

Example: "Shipped 2 FT-11 first thing, FT-12 second thing" under a workstream called `flynnos.portal`.

## Health

- ARCADE: the machine's own last reading (CPU, memory, disk, temperature, waiting updates, backup age) with a plain word: Up, Needs a look (a failed service, clock out of sync, nearly full disk, heat, low power), Stale (the reading is over five minutes old), or No readings yet. A reading the machine did not give is not shown.
- Portal: whether the door answers, the daemon's own version, and this copy's build against the server's.
- Devices: every device the daemon watches (the Up list), worst first, with how long since it was last seen. With none configured it says so.

It refreshes when the change stream says something changed, when you come back to the tab, and every 30 seconds while it is open.

## The routes behind it

All need a signed-in session (an agent token is refused), like every route but health and build.

- `GET /api/v1/home/digest`, optional `?hours=N` (1 to 720) or `?since=N` (a ledger position from an earlier answer), not both. Without either it counts from the mark.
- `POST /api/v1/home/caught-up` with `{"head": N}`, the `head` the page was looking at. A position ahead of the ledger is refused with 409; a stale tab cannot move the mark backwards.
- `GET /api/v1/home/health`.

The mark is a TRON setting (`portal_seen`), written as one recorded change with who, when and why, moved only forward, and rebuilt from the ledger when the daemon opens, so backups and a restore keep it. It holds a ledger position and a time, never item data.

Not here yet: tiles for Home Assistant and power (FT-261, FT-54), which wait on a decision about how that data reaches the Portal.
