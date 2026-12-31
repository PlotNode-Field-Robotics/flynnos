---
id: devices
kind: web-screen
summary: Your own devices, up or off, how to reach them, their notes and the last commands run on them
spec_hash: 7b2d08b928aa60b3
---

# devices

Address: `/devices`

Devices shows the machines Claude may work on for you. Nothing here runs a command or changes a device. The one thing you can do is approve a new device that waits for your yes. To add a device, see [add a device](../guide/add_a_device.md). Open it from Devices in the side menu.

## What you can do

- **See the tiles.** Each device is a large tile: a picture of what kind of device it is on the left, then its name, what it is for and whether it is up or off. Under that are when it was last seen (for a device that is off or unknown: when it was last looked at), when Claude last ran a command on it, and how it is reached; a screen says it runs no commands. The bottom line shows what it runs and its DV number. The tiles sit in groups: **Waiting for your yes** (a warm band across the top), **Machines** and **Screens**, each with how many there are. Three tiles fit across on a desktop and one on a phone.
- **Count and filter.** The line under the title counts the devices that are up, off, down (only when some are), not known yet, screens and waiting. The buttons All, Up, Off, Down (only when some are) and Screens show only those tiles.
- **The picture.** The page picks it from what the device already says about itself (its name, job, system, tags and whether it is a screen): a server, a Raspberry Pi, a tablet, a home hub, a laptop, a ThinkPad, a KVM, a TV, a mini PC or a sensor board. A device none of those fit gets a plain screen picture. Nothing is stored for it.
- **Status is a shape and a word.** Up has a filled dot, off an empty ring, checking a dashed ring, unknown a dash, a screen a small rectangle, and waiting a diamond. Colour is never the only sign.
- **Open a device.** Pressing a tile shows its notes (written in markdown), how to reach it (the login, the address and the port), when it was last used, and the most recent commands run on it. Each command shows why it was run, who ran it, when, and how it ended. The command text itself is folded away: press Command to read it. On a desktop the device opens in a panel on the right, over the tiles; Escape, Back to devices or a press beside the panel closes it. On a phone the device fills the screen and Back to devices returns to the tiles.
- **Its asset.** A device whose record names an asset shows it under Asset, with a link to it; a closed asset reads "(closed)".
- **Its Codex page.** An open device names its Codex page (for example "CDX-83 SLATE: device page") and links to it, or says "No Codex page yet". A Codex article counts as the device's page when it is linked to the device with a relates or references link, either way round.
- **Spot a new device.** A device that has been set up but not yet accepted is marked "Waiting for your yes" and sits in its own warm band at the top. Nothing can run on it until you say yes. What it shows about itself is only what it wrote; nobody has checked it, and it says when it asked to join.
- **Approve it.** Approve on the waiting tile only opens the device; nothing is approved from the tile. Press Approve again under what it says about itself. Your browser asks for your passkey: Touch ID on a Mac, Face ID on an iPhone, the fingerprint on a tablet. One check approves exactly that one device as it was shown: if it changed meanwhile, nothing is approved and the page shows the new facts. and the device turns ready on the page. Approving lets Claude run commands on it with full admin rights. If you cancel, nothing changes. You can also say yes to Claude in a chat. There is no approve-all.
- **The same name again.** If a device of the same name is already on the list, choose "It is *name*, set up again": the page shows old and new side by side (address, login, port, system and SSH fingerprint) and warns when the set of fingerprints differs at all, which is normal after a wipe but otherwise may be another machine pretending to be this one. The older record takes over the new identity and address or "It is another device" (give it another name first, then approve it).

## Up, off and checking

Up or off is what the last look found; the page never contacts a device when it opens, so the list appears at once. A device not looked at yet says "Checking" and fills in within a moment. If it still has no answer after a short while, or this service cannot reach devices at all, it says "Not checked yet". If its last look is more than a few minutes old, it says "Unknown" and the open device shows when it was last looked at. Off is normal for some devices, such as a tablet asleep or a Raspberry Pi in its case, so its tile is dimmed and never drawn in the colour of a fault.

## Always on and Down

A device marked **always on** says so on its tile and when open. Only such a device can show **Down** (a filled square and the word): it has not answered for five minutes. Without the mark, a silent device is Off. A device whose login is silent while a watched address of it answers is Up, and the open device says the login did not answer. Ask Claude in a chat to set or remove the mark.

## What is never shown

The page never shows a device's SSH identity, a key or its location, or what a command printed. A command is shown with anything that looks like a password or token hidden, the same way the `device` tool hides it.

## Example

You open Devices. The bench is up, the tablet is off, and a new device waits for your yes. You open the bench and see that Claude checked its disk an hour ago and that the notes say which socket powers it.

## When something goes wrong

- **Offline or the server is down:** the first time, the page says "Cannot load your devices" and tries again by itself. After a good load, the last answer stays on screen marked "Stale: cannot refresh".
- **No devices:** the page says so and how to add one: ask Claude for the setup line, run it once on the device, and tell Claude yes.

The page asks again every minute while it is visible, and soon after any change.

## See also

- [add a device](../guide/add_a_device.md): the whole way, from the setup line to taking one off
- [Work](../web-screen/work.md): what is going on right now
- [Item](../web-screen/item.md): the page for any record
