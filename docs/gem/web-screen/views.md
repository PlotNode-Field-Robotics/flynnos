---
id: views
kind: web-screen
summary: The Tickets list, in four layouts, with filters, a split view beside the open ticket, and the form for a new ticket
spec_hash: 8a34c09ab6b0316f
---

# views

Address: `/views`

Tickets is where you see all your tickets at once. Kind here lists ticket kinds only; articles are on [Codex](../web-screen/codex.md). Lists of other kinds, such as projects, have no menu entry: [Assets](../web-screen/assets.md) links to the asset list, and the rest open only by address, such as `/views?kind=project`. Use the list to find a ticket, see what needs you, or start a new one.

## What you can do

- **Open it.** Choose Tickets in the side menu, or use the shortcut `g t`.
- **See who made it.** Each row of the list, and the Made by column of the table, says who made the ticket, you or the agent's name.
- **Find tickets.** Type in Search (press `/` to jump there). Every word must match the id, title, status or tags. The number beside the title is how many tickets are shown.
- **Pick a lane.** The pills under the title are quick filters with counts: All, Needs you, Blocked or waiting, In progress, Ready and Backlog. Press one to keep only those tickets, and press it again to clear it. Needs you stays grey until the server says which tickets need you.
- **Filter.** Status (open tickets by default), Priority, Kind and Area narrow the list. More holds the layouts and any smart filters. Blocked on me lists everything waiting on you, the same tickets Needs you and Notifications count, whether or not another ticket blocks them. That includes a ticket handed back to you with an ask, and one blocked by a question nobody has asked yet. Hide FlynnOS leaves out the tickets about FlynnOS itself, except those that need you, and this device remembers the choice. Picking a FlynnOS Area, or following its count on Categories, shows those tickets even with Hide FlynnOS on. On a phone these fold into one Filters button that opens a sheet, with Clear and a button that shows the count.
- **Change the layout.** More, then Layout: List groups tickets under their epic, with "No epic" last, and a group folds when you press its heading. Table has sortable columns. Timeline places tickets on a calendar by due date, or by last change. Board has a column for each status group, and dragging a ticket to another column changes its status. Each card also has a Move to list. A move to a finished status closes the ticket and a move back reopens it, after you confirm. Between done and canceled it is reopened and closed again in one change. A question with no answer is not moved that way: open it to answer or drop it. A bulk edit of status does the same, and names the questions it leaves out.
- **Open a ticket.** On a window at least 1100 pixels wide the list stays on the left and the ticket opens on the right, so the list keeps its place. Table, Timeline and Board use the whole width until a ticket or the New form is open; going back gives the width back. Drag the line between them to resize it, and double-click it to reset. On a narrow window a ticket opens as its own page.
- **Days.** Today, due dates and the timeline are counted in FlynnOS's home time zone, also on a device that is somewhere else.
- **Make a ticket.** Press New (the round plus on a phone). The form asks for a Subject (at most 80 characters) and optionally Kind, Status, Priority, Category, Due date, Parent epic, Blocked by, Tags, Waiting on, Description and Files. Create makes it and shows it in the list. Cancel asks first if you typed something.

The list reads the copy of the tickets kept on this device.

## Example

You press the Needs you lane and see two tickets. You open the first, answer it, and the list stays where it was. Then you press New, type "Order gate hinges", and press Create.

## When something goes wrong

- **Offline:** the list still shows the last copy, and nothing new appears until you are online. A move or a new ticket needs the server and says if it could not be saved. When no clear answer comes back to a move or a bulk edit, it says it is not known whether it was saved; a bulk edit keeps its preview, and applying again does not write it twice.
- **Nothing shows:** "Nothing matches" means the words and filters leave nothing; press Clear the filters. "No tickets here" means this device has no copy yet.
- **A save is refused:** the ticket stays where it was, and the page says why.

## See also

- [Item](../web-screen/item.md): the ticket page
- [Work](../web-screen/work.md): who holds what and what is next
- [Search](../web-screen/search.md): find any record
- [task](../item-kind/task.md): the fields and statuses
- [epic](../item-kind/epic.md): the groups in the list
