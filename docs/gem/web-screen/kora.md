---
id: kora
kind: web-screen
summary: Is everything fine, what is wrong now, which phone alerts were worth it, and your devices
spec_hash: b65641d600b8dfbf
---

# kora

Address: `/kora`

Kora is the watcher of your devices. This page is made to be read in one glance. Open it from Kora under More in the side menu. A phone notice from her lands on that alert.

## What you can do

- **Read the status line.** One calm "All good", or how many things need you, with when she last heard from your devices. It never says fine when her data is old, when she is not taking new data, or when the page cannot read her.
- **See what is wrong now.** Plain facts only, by the same rule that decides what may go to your phone ([flynnosd.kora](../settings/flynnosd.kora.md)): an always-on device gone quiet, a drive or file system fault, an expected service not running, a disk nearly full, one problem on several devices, and what she rates urgent. Each row says the device and what is wrong, for how long, and the one thing to do first. With nothing wrong there is no such list. No line from a log is in a row.
- **Open a row.** It says what to do and since when. "Got it" stops phone notices about it while it lasts, 30 days at most. "Snooze 1 day" and "Snooze 1 week" stop them for that long. If it gets worse you are told again. "Tell me again" undoes a stop. Nothing on any device changes.
- **Say which alerts were worth it.** "Sent to your phone" lists the notices Home Assistant took, newest first: when, device, what and how long it lasted. A reminder, a "cleared" or the daily digest is not another alert. Tap "Worth it" or "Not worth it"; "Undo" takes it back. The count above says how many marked ones were worth it, and that the decision is on January 14. The mark is yours alone: only a signed-in person can set it.
- **Look at your devices.** One line each, trouble first and those asleep or off on purpose last and dimmed: the name and on, off or asleep, then disk trouble or updates waiting only when there are some. Updates show here and do not buzz the phone. Tap a device for its Tentacle version, services, other open problems and unexplained errors. "What was wrong on a day" lists the problems of a chosen day. "None reported" means Kora holds nothing, not that all is well. Kora does not know how full a disk is until it is nearly full.
- **Read what she noted in the logs.** The link at the bottom opens the list of everything she has open, guesses from log lines included. A problem there shows the line that came from the device, as plain text.

## Example

Your phone says a box is not answering. You tap it, read "Check its power and network", press "Snooze 1 day" because you know it is unplugged, and mark it "Not worth it".

## When something goes wrong

- **Offline or the server is down:** with an earlier answer the status line says what you see is out of date and offers Try again. With none it says it cannot read Kora.
- **"Kora no longer keeps this one":** the notice is old and the record has been dropped from memory.

## See also

- [Devices](../web-screen/devices.md): each device, up or off
- [flynnosd.kora](../settings/flynnosd.kora.md): the settings, with the phone switch
