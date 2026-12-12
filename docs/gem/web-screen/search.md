---
id: search
kind: web-screen
summary: Search: find items from the index kept on this device, with answer cards, and capture what you typed
spec_hash: 7429a35b7a9099fc
---

# search

Search, at `/search`: the magnifying glass at the top right of every signed-in screen (it is no longer in the side menu). It is the same box as the command palette (the Cmd K or Ctrl K shortcut; the palette's Commands button is hidden for now), without the command list.

Type and the box answers at once from a copy of the item index kept on this device (id, kind, title, status, tags, last change, version, and the category, priority, parent id, category and area labels, ticket lane and needs-you flag when an item has them: nothing else). The best match is an answer card with those fields; the other matches are rows, and picking a row makes it the card. A footer says how many items the copy holds and when it was last synced. Every word typed has to match the id, title, tags, kind or status. Prefixes: `t:` tickets only, `n:` notes only; in the palette `>` lists commands only.

The copy comes from `GET /api/v1/index`: the first visit reads the whole list, after that only what changed since the marker. The marker is the server's epoch plus its head position; when the epoch is not the one held (the daemon restarted, a backup was restored, or the model changed what a row holds) or the server says reset, the whole copy is dropped and read again. Signing out drops it too. People records are never in it. Offline, the last copy still answers and the footer says so; the server stays the source of truth.

Typing text that is not a prefix search also shows a Capture this card. One press sends the text to `POST /api/v1/capture` (no kind asked; it lands in the inbox and is filed later). If the network is down it says nothing was sent; it does not queue (the Capture screen does).

Why: finding something should not wait on the network, and the copy on the device must never outlive the server's history or keep what the server now treats as sensitive. A card shows only rows the server sent, never sample rows (RL-16).
