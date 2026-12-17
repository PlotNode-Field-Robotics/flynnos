---
id: settings
kind: web-screen
summary: The one place for the Portal's settings: the start page, the Home tiles, the side menu and the "Show me" switch, plus the way to Profile and Security
spec_hash: 5b43b85ebbddf4a2
---

# settings

Address: `/settings`

Settings holds every setting of the Portal except how it looks, which is on Profile. All of them are kept on this device only. Each device keeps its own, and nothing is sent to the server.

## What you can do

- **Go to Profile.** Appearance (theme, text size, motion), how the side menu sits, and the way to Security.
- **Edit the side menu.** This turns on the menu's edit mode, the same as the lock button beside the FlynnOS title. Each entry gets a drag handle and an eye that hides it. You can also press the handle and use the up and down arrow keys. Reset puts back the first order, and Done ends editing. On a phone the menu opens so you can see it.
- **Switch Follow Claude ("Show me") on or off.** The button says "On" or "Off". On, Claude may put a page on this tab, and the pointer at the top right says when and lets you stop it. That pointer only shows while Claude is showing something, so this is where you turn following back on.
- **Go to Security or All screens.** Two more lines that open those pages.
- **Choose the Start page.** A menu of the Portal's screens. This device opens on the one you pick. The default is Home. It applies when you sign in or open the bare address, once for that page load. Pressing Home later, or following a link, never sends you elsewhere.
- **Choose Home tiles.** A switch for each tile at the top of Home: Power, ARCADE, HA, Pi 5, S.A.W., Media server and Portal health, plus any other Home Assistant tile the server has set up. All are off at first. A tile whose source is not set up still switches, but says "Not set up" and shows no value on Home.

## Example

You use the Portal on your phone mostly for tickets. You open Settings, set the Start page to Work, and switch on the Power tile. Next time you open the app it starts on Work.

## When something goes wrong

Every choice is saved on this device, so it works offline. The list of Home Assistant tiles comes from the server: with no connection it cannot tell which tiles are set up, so the "Not set up" notes may be missing until it is back.

## See also

- [Profile](../web-screen/profile.md): theme, text size, motion and the side menu layout
- [Security](../web-screen/security.md): passkeys and devices
- [All screens](../web-screen/more.md): every place in the Portal
- [Home](../web-screen/home.md): where the tiles show
- [portal settings](../settings/flynnosd.portal.md): the server side of the Portal
