---
id: changes
kind: web-screen
summary: A dated log of what got done, and below it every recent batch of changes, each with an Undo button while undo is still allowed
spec_hash: 39b5721f4befb31c
---

# changes

Address: `/changes`

Recent changes answers "what got done?". At the top is a log of short status updates, newest first. Below it, folded away, is the raw list of every change from the last day, where you can take one back. Open it from All screens, then Recent changes.

## What you can do

- **Read the status updates.** Each has its date and time, how long ago, a health word when one was set (On track, At risk, Off track or Complete), a title, a few lines, links to the tickets it is about, and who wrote it. A corrected one says when and by whom. Show older brings the next ten. A new update appears by itself. Ticket ids, decision ids and web addresses in an update are links.
- **Open the raw list.** Every change (raw) is closed at first. A row is one batch of writes made together, so an agent's tidy-up of ten tickets is one row. It shows who made it, its receipt such as `rc-12`, when, the reason ("No reason was recorded." if none), how many items with a few titles, and the kinds of change.
- **Undo.** Where undo is allowed, the row has Undo and says how long it has left, such as "can be undone for 14 minutes more". You have 15 minutes. The undo puts the old values back and is recorded as a new change by you. Nothing is erased.
- **Read why there is no Undo.** Instead of a dead button the row says why: "Too late." after the 15 minutes, a rule when it is another person's or agent's change, that it was already undone and by which receipt, that the batch also touched records the Portal does not show, or that this kind of change cannot be undone here.
- **Refresh.** Refresh changes reads both parts again. The page also looks again every 30 seconds and when something changes.

Status updates are written by Claude, not on this page. Say "update status" and it writes one covering what happened since the last. Before the first one, the page says what the log is for.

## Example

You close three tickets on your phone by mistake. You open Every change (raw) and see "You (Portal), 1 minute ago, 3 items (close)". You press Undo. The tickets reopen, the page says "Undone: rc-12. The undo is recorded as a change by you.", and a new row "Undid rc-12" appears.

## When something goes wrong

- **Offline or no answer:** the page says "Could not load the status updates" or "Could not load recent changes" and suggests Refresh changes. If it already had a list, it keeps it and says it may be out of date.
- **Someone changed it first:** if the items moved on after the row was listed, nothing is undone. The page says why and reads the list again.
- **Older changes:** the raw list covers the last day and at most 30 batches. A change that has dropped off cannot be undone here.

## See also

- [Item](../web-screen/item.md): open a ticket from an update
- [Home](../web-screen/home.md): what changed since you last looked
