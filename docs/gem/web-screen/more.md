---
id: more
kind: web-screen
summary: All screens: one list of every screen, built from the screen files (Tickets and Codex for Views), then this build and install; no settings
spec_hash: 6eb7a81d5e4ace22
---

# more

**All screens**, at `/more` (the side menu, near the bottom; or the palette, "Go to All screens", `g i`). The old address `/index` sends here without adding a history step (see `web-screen/index`).

One list of every place in the Portal, one row each: Home, Search, Capture, Notes, Assets, Settings, Profile, Security, Recent changes, Work, Decisions, Checkpoints and open loops, GitHub, Help, Review, Tickets and Codex today. The list is built from the screen files (`web/src/screens`, one per screen, in their `order`), so a new screen appears here by its file and the page keeps no second copy. A screen whose file has no `label` (sign-in, enrol, a single item) is not a place to land and is left out, and so is this page. Views is not a row of its own: it is listed by **Tickets** and **Codex**, the side-menu entries that open it preset to a kind.

Under the list: **This build** (the app's version, the server's, and whether an update is ready) and **Install on a device** (how to add FlynnOS to an iPhone Home Screen: Safari, Share, Add to Home Screen; or the install icon in Chrome), each a sheet over the page.

No setting lives here. The start page and the Home tiles are on Settings (see `web-screen/settings`); theme, text size and motion are on Profile (see `web-screen/profile`).

Each row is a big button (at least 44 px) with the screen's name and one line on what it is. The page follows Appearance, nothing on it scrolls sideways at the largest text size, and it is in the touch-size check on the phone.

Why: one page that shows every place, with no two pages of the same name (FT-541 audit).
