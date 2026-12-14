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

- **See the list.** Each row has the device's name, what it is for, what it runs, and whether it is up or off.
- **Open a device.** Pressing a row shows its notes (written in markdown), how to reach it (the login, the address and the port), when it was last used, and the most recent commands run on it. Each command shows why it was run, who ran it, when, and how it ended. The command text itself is folded away: press Command to read it. On a phone the device fills the screen and Back to devices returns to the list.
- **Spot a new device.** A device that has been set up but not yet accepted is marked "Waiting for your yes" and sits in the list with a warm outline. Nothing can run on it until you say yes. What it shows about itself is only what it wrote; nobody has checked it, and it says when it asked to join.
- **Approve it.** Press Approve under what it says about itself. Your browser asks for your passkey: Touch ID on a Mac, Face ID on an iPhone, the fingerprint on a tablet. One check approves exactly that one device as it was shown: if it changed meanwhile, nothing is approved and the page shows the new facts. and the device turns ready on the page. Approving lets Claude run commands on it with full admin rights. If you cancel, nothing changes. You can also say yes to Claude in a chat. There is no approve-all.
- **The same name again.** If a device of the same name is already on the list, choose "It is *name*, set up again": the page shows old and new side by side (address, login, port, system and SSH fingerprint) and warns when the set of fingerprints differs at all, which is normal after a wipe but otherwise may be another machine pretending to be this one. The older record takes over the new identity and address or "It is another device" (give it another name first, then approve it).

## Up, off and checking

Up or off is what the last look found; the page never contacts a device when it opens, so the list appears at once. A device not looked at yet says "Checking" and fills in within a moment. If it still has no answer after a short while, or this service cannot reach devices at all, it says "Not checked yet". If its last look is more than a few minutes old, it says "Unknown" and the open device shows when it was last seen. Off is normal for some devices, such as a tablet asleep or a Raspberry Pi in its case, so it is shown quietly and never as a fault.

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
