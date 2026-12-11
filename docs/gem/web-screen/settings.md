---
id: settings
kind: web-screen
summary: Settings: one list to Profile, editing the side menu, the Show me switch, Security, More (build, install, appearance) and All screens
spec_hash: 92a79304ab5de4b8
---

# settings

Settings, at `/settings` (the side menu, near the bottom, with a cog wheel). One list, and each line opens the place that holds those settings: Profile, editing the side menu, Security, More (this build, install, start page, Home tiles, appearance) and All screens. One line is a switch instead: Follow Claude ("Show me").

- **Edit the side menu:** turns on the menu's edit mode, the same as the lock button beside the FlynnOS title (or holding the title). Each entry gets a drag handle (drag it, or press it and use the up and down arrow keys) and an eye that hides it. Reset puts back the first order. The order is kept on this device for now, because the server has no place for per-person settings yet.

- **Follow Claude ("Show me"):** On or Off, kept on this device. On, Claude may put a page on this tab; a small pointer in the top bar says when and offers Stop following. The pointer shows only while a show is in play, so this switch is where following is turned back on.

Why: Home Assistant keeps settings on a page of their own (FT-541), so the menu stays short.
