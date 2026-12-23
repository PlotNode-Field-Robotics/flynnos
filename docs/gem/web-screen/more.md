---
id: more
kind: web-screen
summary: One list of every screen in the Portal, plus the build you are running and how to install it
spec_hash: 6eb7a81d5e4ace22
---

# more

Address: `/more`

All screens lists every place in FlynnOS in one page, so you can reach a screen that is not in the side menu. Under the list are two sheets: what build you are running, and how to install the Portal on a device. There are no settings here.

## What you can do

- **Open it.** Choose All screens under More in the side menu, or use the shortcut `g i`.
- **Go to a screen.** Each row is a button with the screen's name and one line on what it is. The rows follow the order of the screen files: Home, Search, Capture, Notes, Assets, Settings, Profile, Security, Recent changes, Work, Decisions, Checkpoints and open loops, GitHub, Help, Review, Tickets, Codex and Categories. The list is built from the screen files, so a new screen shows up by itself. Screens that are not a place to land, such as sign-in or a single item, are left out. The ticket list opens as Tickets, never as a plain Views row; Codex is its own screen.
- **See This build.** It shows the version of this app, the newest version on the server, the server, and whether an update is ready. "Ready: reload to use it" means a newer one waits.
- **Read Install on a device.** On an iPhone, open the page in Safari, tap Share, then Add to Home Screen. On Chrome use the install icon in the address bar. Once installed, the shell opens without a network, but data still needs the server.

## Example

You want the list of past changes but it is not in the side menu. You press `g i`, then the row Recent changes. Later you open This build and read "Ready: reload to use it", so you reload.

## When something goes wrong

**Offline:** the list itself needs no connection. In This build, a value the app cannot read says "not known".

## See also

- [Settings](../web-screen/settings.md): the start page, Home tiles and the side menu
- [Profile](../web-screen/profile.md): theme, text size and motion
- [Home](../web-screen/home.md): where you land
