---
id: index
kind: web-screen
summary: All screens: every screen as a plain card, built from the router's list, and the start page for this device
spec_hash: 9b4a429d565bd53d
---

# index

All screens, at `/index` (More, then All screens; or the palette, "Go to All screens", `g i`). One page that lists every screen of the Portal as a plain card: Home, Search, Capture, Assets, More, Security, GitHub and Views today. The list is the router's own list of screens (`SCREENS` in `web/src/lib/router.svelte.ts`, read from the screen files in `web/src/screens`, one per screen, in their `order`), so a new screen appears here by its file, and the page keeps no second copy. Screens whose file has no `label` are not a place to land (sign-in, enrol, a single item, this page) and are left out.

Each card is a big link (at least 44 px) with the screen's name and one line on what it is. Under each card is a **Make start** button that makes that screen this device's start page; on the chosen screen it reads **Start page** and is pressed.

**Start page.** Each device chooses the screen it opens on. The choice is kept on this device only, in the browser's own storage under one key, and is never sent to the server, the same way Appearance is kept. It is chosen on this page (the button under a card) or on More (the Start page choice, above Appearance). The default is Home. When you sign in or open the bare address `/` and your start page is not Home, the Portal opens that screen once for that page load, without adding a history entry; tapping Home afterwards, or following a link to any other screen, is never sent elsewhere. A reload of the bare address `/` (also an update reload or a new tab) opens the start page again, since it counts as a new page load. A stored value that is not one of the listed screens counts as Home.

It follows Appearance: the theme, the text size and the motion setting apply, and nothing on the page scrolls sideways at the largest size. The page is in the touch-size check on the phone, and in the accessibility report (which only reports).

Why: with more screens than the five places in the bottom bar, one page shows them all, and each device can open on the one it uses most. A start page set in `flynnos.toml` for all devices is not built; the per-device choice needs no server change.
