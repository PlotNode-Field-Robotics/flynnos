---
id: notifications
kind: web-screen
summary: "Notifications: one row per waiting thing; the bell's page on a phone, a centred box on a big screen"
spec_hash: aaae53518a0df3f8
---

# notifications

Notifications, at `/notifications`. The bell at the bottom of the side menu opens it, with the count in a bubble beside the word.

One row per waiting thing: power changes waiting for your Face ID (first), items waiting on you, ARCADE needing a look, and devices that are down. A row opens its item or the screen where its reading is; an approval row opens the approval page. With nothing waiting it says so. Only real answers make rows (RL-16).

- **On a phone** (below 870 px) the bell goes to this page, like every other place. Back in the top bar returns to where you were.
- **On a big screen** the bell opens the same rows in a box in the middle of the screen, the way Home Assistant opens its dialogs. Escape, the close button or a click outside closes it.

Home no longer lists what waits on you; this is the one place for it.

Why: the list used to open inside the side menu, which was awkward on a phone (FT-541).
