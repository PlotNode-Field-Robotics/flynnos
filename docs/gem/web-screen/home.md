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

## The Line

One sentence under the greeting, put together from fixed templates and real values; no model writes it. A phrase is only there when its value is, and each phrase is a link (44 px) that jumps to the part of the page it is about:

- How things are: "All quiet.", "Something needs a look.", "Readings are old." or "No readings yet." (the same four states as the light, below).
- ARCADE needs a look, and how many devices are down, when the health strip says so.
- The battery, only while Home Assistant is alive, the tile is fresh and the ask worked, and only when exactly one fresh entity is clearly a battery percentage (unit "%" and the whole word "battery" in its label), for example "Battery 84%."; two candidates or none means no phrase. When Home Assistant is not answering it says that instead, and a stale number is never put in the sentence.
- "One waiting on you.", "3 waiting on you." or "Nothing waits on you.", from the digest.
- "4 changes since you looked." or "Nothing new since you looked.", only when a catch-up mark is set.

"Nothing" is a claim only a fresh answer can make. When the last ask failed, or the last good answer is over five minutes old, "Nothing waits on you." and "Nothing new since you looked." are left out, and a count that is kept is marked, for example "4 changes since you looked (old reading)." With no answer from the server there is no digest, so it claims nothing about what waits or what changed.

A phrase whose part of the page is missing goes to the top of Home instead of doing nothing.

## Light as status

The same real answers (the health strip and the digest's "needs you" list) drive a small light that is on every screen, not only Home, so a day spent in other tabs still shows it:

- **ok** (all quiet): both answers are in and ARCADE reports up. Tab icon as usual, title "FlynnOS".
- **needs a look**: questions waiting on Flynn, plus ARCADE saying it needs a look, plus devices that are down. Amber tab icon with a mark, title "(2) FlynnOS" with the count. Needs outranks stale: if something needs a look it stays amber and keeps its count even when the last ask failed or is old (the Line then marks the count as an old reading).
- **stale**: nothing needs a look, but a reading is old, a device reading is old, or the last ask failed or is over five minutes old. Dashed grey icon, title "FlynnOS (old readings)". The last values stay on screen.
- **unknown**: no answer yet, or ARCADE has no readings. Plain grey ring. It never says "all quiet" without evidence.

Where it shows: the tab icon and title, the iPhone status-bar tint (the theme colour), a thin edge on the side menu (left) and the top bar (bottom, on a phone), and the Line on Home. What needs a look is listed under **Notifications** at the bottom of the side menu: one row per waiting thing (power changes waiting for Face ID, items waiting on you, ARCADE needing a look, devices down), each opening its item, with the count in a bubble beside the word (on the rail and in the drawer too). Colour is never the only signal: the Line's words, the count, the dashed pattern and the icon shape say the same.

Movement: the edge flashes once, softly, when the state or the count really changed, and never otherwise. With reduced motion it does not move at all. It asks the server every minute while the tab is visible, when the change stream speaks, and when the tab comes back, never while the tab is hidden and at most once every ten seconds (an early cue becomes one later ask).

Not here yet: a trend ("climbing"), and a "things today" count (no route gives due work for today).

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

## Home tiles (widgets)

At the top of Home sits a row of small tiles. **All are off until Flynn turns them on** (Settings, Home tiles), per device. With none on, Home shows one quiet line, "No tiles are on.", and a **Choose tiles** button (44 px) that opens Settings.

The named set: **Power**, **ARCADE**, **HA**, **Pi 5**, **S.A.W.**, **Media server** and **Portal health**. Each is one or two quick facts and a word, drawn by the Portal from what ARCADE already knows:

- **ARCADE**: the machine's own word from the health strip (Up, Needs a look, Stale, No readings yet) and its first reason or how old the reading is.
- **Portal health**: whether the door answers, and the daemon's own version.
- **HA**: the link between ARCADE and Home Assistant: Up, Connecting, Not answering (with when it was last heard), or Not set up.
- **Power**, **Pi 5**, **S.A.W.**, **Media server**: the facts of the `[[ha_read.tile]]` whose id is `power`, `pi5`, `saw` or `media`. Any other configured Home Assistant tile is also offered in the list under its own label. A tile the daemon has not set up says "Not set up" and shows no value; it never borrows a number.

Home Assistant tiles (entities that ARCADE reads and the Portal draws itself, F-073; only the entities you listed ever appear, as outside data):

- Nothing is set up: one quiet line, "No Home Assistant tiles are set up.", and each chosen tile says Not set up.
- The server cannot be asked at all: each Home Assistant tile says "Not available" (never "Not set up"). The ARCADE tile goes grey and say "Old." when health cannot be read again.
- Fresh: a green edge and the real value with its unit.
- Home Assistant is down or silent: the tile goes grey, keeps the last value, says "Old. Last heard 10 min ago", and a line above explains.
- Home Assistant says unavailable or unknown, or nothing has arrived yet: the tile says Unavailable, Unknown or "No value yet". Never a made-up number.
- The Portal cannot reach ARCADE: every tile is grey and the line says how long ago the last values were true, with a **Try again** button (44 px, touch first).

The page asks ARCADE (`GET /api/v1/tiles`, signed in only) every 10 seconds while Home is on screen, and the health strip as above; the browser never talks to Home Assistant and holds no Home Assistant credential. The row never writes anything.

Phone (390 px) and desktop (1440 px): the tiles wrap into a grid, with no sideways scroll.

Why: a dashboard that shows made-up data is worse than an empty one (RL-16). The tiles are the glance version of the data, in the Portal's own look and under its sign-in (F-073); they stay off until Flynn wants them (FT-54).
