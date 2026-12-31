---
id: kora
kind: web-screen
summary: What is wrong on your devices, which one, what to do and since when, with a snooze for the phone notices
spec_hash: b65641d600b8dfbf
---

# kora

Address: `/kora`

Kora is the watcher of your devices. This page lists the problems she has open, and shows problems only: it does not say how every device is doing. A phone notice from her opens the one it is about. Open the page from Kora under More in the side menu.

## What you can do

- **See what is open.** Under "Open problems", each card says what is wrong, which device and since when. The ones she has advice for are first.
- **Open one.** It says what to do, since when, and the line that came from the device. That line is shown as plain text and is never followed.
- **Stop the notices.** "Got it" stops phone notices about it while it lasts, 30 days at most. "Snooze 1 day" and "Snooze 1 week" stop them for that long. If the problem gets worse you are told again. "Tell me again" undoes a stop. For a problem that is part of a notice about several devices, that notice stops too. Nothing on any device changes. With phone notices off there is nothing to stop, and the page says so.

- **Mark an alert.** Inside a problem's card, each of its alerts has a line saying what it is and when, then "Right", "Wrong" and "Not worth telling me" record your mark with one tap. It is stored as yours, apart from any agent's, and yours wins. "Undo" takes back your last tap. A problem with no alert still kept has no buttons and says so. An alert that is under "For you to check" is shown only there, and the card says to mark it there. Where one problem has both what she would report and the ticket she would open, each line starts with "Would report", "Would act" (a fix she would try) or "Would open a ticket". The page reads only the newest 500 alerts, and says so where that may be why a card has nothing to mark.
- **For you to check.** A short list of chosen alerts, at most 20, when one has been set.

- **See all devices.** "All devices" lists each device Kora knows: up or not, its Tentacle version, updates waiting, disk trouble, expected services, other open problems and unexplained errors. "None reported" means Kora holds nothing, not that all is well. Pick a day to see what was wrong then, since when and, for a failed unit, which one; only the newest 500 problems are searched, and the page says when a day may be incomplete. It only reads.

Phone notices that are due and that Home Assistant did not take are listed at the top until they are sent.

## Example

Your phone says a box is not answering. You tap it, read "Check its power and network", and press "Snooze 1 day" because you know it is unplugged.

## When something goes wrong

- **Offline or the server is down:** with an earlier answer the page says what you see is out of date and offers Try again. With none it shows nothing.
- **"Kora no longer keeps this one":** the notice is old and the record has been dropped from memory.

## See also

- [Devices](../web-screen/devices.md): each device, up or off
- [flynnosd.kora](../settings/flynnosd.kora.md): the settings, with the phone switch
