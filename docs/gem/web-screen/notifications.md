---
id: notifications
kind: web-screen
summary: Everything waiting on you in one list: power changes to approve, tickets that need your answer, and machines that need a look
spec_hash: aaae53518a0df3f8
---

# notifications

Address: `/notifications`

Notifications is the one place that lists what waits on you. The bell at the bottom of the side menu opens it, with a count beside the word. Open it when the count is above zero.

## What you can do

- **Open the list.** On a phone the bell goes to this page, and Back in the top bar returns to where you were. On a wide screen it opens the same list in a box in the middle of the screen. Escape, the close button or a click outside closes the box.
- **Read the rows.** The list has one row per waiting thing, in this order. First power changes that wait for your Face ID. Then, when rules or procedures are proposed, one row such as "3 rules wait for your yes": it opens them on Home, has no ×, and goes when you have decided them. Then tickets waiting on you, each as its id and title, one line of what you have to do and how long it has waited, with "N more waiting on you" opening Work if there are more than listed. Then "ARCADE needs a look" with the reason. Then each device that is down.
- **Act on a ticket.** **Done** means your part is done: it stops waiting on you and goes back to the agents with a note. **Not now** puts it off until tomorrow, next week or a day you pick, at most 30 days ahead; it leaves the list until then. **Open** goes to its page. A ticket that only waits on an asked question is not listed: the question is. A ticket an agent handed to you as it stopped work has no **Done**: open it and tell the agent. Other kinds of item only have **Open**. A question has **Answer** instead of Done: pick a choice or write your own, read it back, press Send answer, then pass Face ID or Touch ID.
- **Take a tap back.** After Done or Not now, **Undo** stays for a few seconds at the top of the list, one for each item you changed.
- **Clear a row.** The × on a row takes that one row out of the list, and **Clear all** takes every row shown that can be cleared. It asks nothing, and **Undo clear** stays for a few seconds. Clearing changes no ticket: it is not closed, put off or edited. The number on the bell and in the browser tab counts only rows you have not cleared, so **Clear all** takes both to zero, apart from the row for proposed rules. Home, Now, Work, the ticket list and what agents are told still show everything that waits on you. A cleared ticket stays cleared on your phone and computer until the ticket changes, gets a new comment or is handed to you again with a new ask. A cleared approval, ARCADE or device row is remembered on this device only. **Show cleared** lists what you cleared.
- **Open a row.** A power change opens the approval page. A ticket opens its page. ARCADE and device rows open Home.
- **Read the count.** The bubble counts every row you have not cleared, including tickets the list does not show (until you clear the "more" row). The browser tab shows the same number.

With nothing waiting it says "Nothing waiting." Before the first answer it says "Checking." Only real readings make rows.

## Example

The bubble says 3. You press the bell and see "Set Inverter A charge current to 30 A" waiting for your Face ID, "FT-21 Pump hums at night" waiting on you, and "Heat pump: down". You open the ticket first and answer it.

## When something goes wrong

**A button fails:** a line says what happened and whether anything was saved. The row stays. If the item changed since the list was read, the list reads it again; look, then press again.

**Offline or the server is down:** the list shows the last readings it has, and a part it never read adds no row. If the last look failed and there is no row, it says "Could not check. Something may be waiting.", so look again when you are back online.

## See also

- [Approve](../web-screen/approve.md): say yes or no to a power change
- [Work](../web-screen/work.md): everything waiting on you, with the rest of the work
- [Home](../web-screen/home.md): ARCADE health, the Devices line and the names of watched addresses that are down
