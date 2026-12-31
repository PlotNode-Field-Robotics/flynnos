---
id: home
kind: web-screen
summary: The first screen: how things are, what changed while you were away, open loops and the health of your machines
spec_hash: fdb74a212137d29e
---

# home

Address: `/`

Home answers three questions in one look: is everything fine, what changed since I last looked, and what is still open. Open it when you sit down to work, or after being away.

## What you can do

- **Read the Line.** The sentence at the top is made from fixed phrases and real readings, never written by a model. "All quiet." means the machines look healthy. "Readings are old." and "No readings yet." say why it cannot tell. When something needs a look it gives no overall phrase. It can also say "ARCADE needs a look.", which watched addresses are down (from the watch list, which is not the Devices list; up to three are named, the rest counted), and how many changes there are since you looked. Each phrase is a link that jumps to its part of the page. A phrase appears only when its value is known.
- **Look at Focus.** Four short groups with their counts: Your asks (open tickets you made yourself), Needs you (what waits on you: the same list Now, Work and the brief give, with one row for all proposed rules; Notifications leaves out what you cleared there), In progress, and Blocked or waiting. Each shows up to five rows; a row opens its ticket. Needs you lists the oldest ticket number first, so a new ask can be under "And N more"; the other groups list the newest change first. "And N more" opens the ticket list with that lane picked, and All tickets opens the whole list. Your asks has no such link, because the list has no filter for who made a ticket. A ticket an agent wrote down for you is not counted as your ask. A ticket blocked by a question nobody has asked you yet counts as waiting on you.
- **See what changed.** Under Since you last looked, finished work comes first, under Finished: closed tickets (Shipped), new status updates and new decisions. The other changes follow, grouped by workstream: the category's name, else what kind of thing it is. Each line says what happened to how many items, such as Shipped 3 or Stuck 1, and names up to three; open one to read it. Readings and checkpoints are only counted, one line each. Changes you made yourself are left out. Up to 12 workstreams show, then "And N more".
- **Choose the window.** Mark caught up moves one marker up to what you have just read. The marker is kept on the server, so what you saw on the phone is not news on the Mac. Until you set it, Home lists nothing, and says so. Look back a day and Look back a week list changes from that long ago instead; opening an item and pressing Back returns to the same choice. Back to since last caught up returns to the marker.
- **Check open loops.** Open loops lists what is owed and not finished, such as a reply to wait for or a thing to check. It shows the newest 20 and then "And N more". A loop an agent owes that starts `WAKE:` is a note for whoever picks the work up, so Home leaves it out; [Checkpoints and open loops](../web-screen/loops.md) still lists it. Any other such loop shows without the `WAKE:`. A loop's id and "And N more" open [Checkpoints and open loops](../web-screen/loops.md), and a link there opens [Work](../web-screen/work.md). To act on what needs you, use Notifications.
- **Check health.** Health shows ARCADE, the machine FlynnOS runs on (CPU, memory, disk, temperature, updates waiting, last backup), and the Portal. A reading nobody took is left out, not guessed. Under them one line, such as "Devices: 5 up, 5 off, 3 screens.", gives the same counts as [Devices](../web-screen/devices.md), read the same way, and opens it. If they cannot be read, the line says so.
- **Show tiles.** Settings, Home tiles, turns on small tiles such as power, ARCADE and Portal health. All are off at first, and the choice is kept on this device.

Rules waiting for you lists each proposed rule in full. Tick the ones you agree with and press Confirm with Face ID / Touch ID: one passkey check confirms exactly those ids and versions, at most 25. If any of them changed, none is confirmed. A proposed procedure is linked there and is read and confirmed on its own page. If a rule you confirmed says it replaces one that is still live, Home says so and links to retiring the old one (after the switch-over, for a rule that waits for it).

## Example

You open Home on the phone at 7 in the morning. It greets you with "Good morning, Flynn". The Line says "All quiet. 4 changes since you looked." Since you last looked says Shipped 2 under Finished. You read them, then press Mark caught up. The next time you open Home it starts from there.

## When something goes wrong

- **Offline or the server is down:** a part that cannot load says so, "Cannot load what changed" or "Cannot read health right now", and tries again by itself every 30 seconds. If it had an answer, the last one stays and says it could not be refreshed. Tiles go grey and say when they were last heard.
- **The live stream stops answering:** every screen shows "Reconnecting to the server" until it is back. A stream that has been quiet for a minute is opened again to check it, so a dead one is noticed even when nothing changes.
- **Mark caught up fails:** the page shows the reason and the marker stays where it was.

## See also

- [Work](../web-screen/work.md): who holds what, and what is next
- [Search](../web-screen/search.md): find any ticket
- [Settings](../web-screen/settings.md): choose the tiles
- [Notifications](../web-screen/notifications.md): what needs you
