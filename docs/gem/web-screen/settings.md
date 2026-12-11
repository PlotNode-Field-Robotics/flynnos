---
id: settings
kind: web-screen
summary: Settings: every setting but Profile's: the list to Profile, menu editing, the Show me switch, Security and All screens, then the start page and Home tiles
spec_hash: 5b43b85ebbddf4a2
---

# settings

Settings, at `/settings` (the side menu, near the bottom, with a cog wheel). Every setting of the Portal lives here, except Profile's own (appearance and how the side menu sits). All of them are kept on this device.

First a list. Each line opens the place that holds those settings: Profile, editing the side menu, Security and All screens. One line is a switch instead: Follow Claude ("Show me").

- **Edit the side menu:** turns on the menu's edit mode, the same as the lock button beside the FlynnOS title (or holding the title). Each entry gets a drag handle (drag it, or press it and use the up and down arrow keys) and an eye that hides it. Reset puts back the first order. The order is kept on this device for now, because the server has no place for per-person settings yet.

- **Follow Claude ("Show me"):** On or Off, kept on this device. On, Claude may put a page on this tab; a small pointer in the top bar says when and offers Stop following. The pointer shows only while a show is in play, so this switch is where following is turned back on.

**Start page:** a menu of the Portal's screens (the router's own list, less Views, which only Tickets and Codex open); the choice is the screen this device opens on. It is kept on this device only, in the browser's own storage under one key, and is never sent to the server. The default is Home. When you sign in or open the bare address `/` and your start page is not Home, the Portal opens that screen once for that page load, without adding a history entry; tapping Home afterwards, or following a link to any other screen, is never sent elsewhere. A reload of `/` (also an update reload or a new tab) opens the start page again. A stored value that is not one of the listed screens counts as Home.

**Home tiles:** a list of switches (each at least 44 px, with its name as the label) for Power, ARCADE, HA, Pi 5, S.A.W., Media server and Portal health, plus any other Home Assistant tile the daemon has set up. All are off at first. A switch for a tile whose source is not set up still works but is marked "Not set up", and its tile on Home shows that instead of a value. The choice is kept on this device only (browser storage, key `flynnos.widgets`) and is never sent to the server; each device keeps its own. Home's **Choose tiles** button opens this page. See `web-screen/home`.

Why: Home Assistant keeps settings on a page of their own (FT-541), so the menu stays short and every setting is in one place.
