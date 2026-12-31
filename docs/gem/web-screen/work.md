---
id: work
kind: web-screen
summary: Who is working on what right now, what waits on Flynn, what is blocked, what is next and what is due
spec_hash: 4ae8eb9efc16c19e
---

# work

Address: `/work`

Work answers "where are we" without opening Claude. It lists open tickets in groups, so you can see in one look who has hold of what, what needs you, and what is stuck. It only reads: nothing here changes a ticket. Open it from Work under More in the side menu.

## What you can do

- **See who is working.** Working now lists each hold an agent has taken on tickets: the agent, its session, the tickets it holds, and how many minutes the hold has left. Other sessions leave those tickets alone until it ends.
- **See what needs you.** Waiting on Flynn lists what waits for your answer or decision, the same list Home and Now show, and Notifications apart from what you cleared there.
- **See what is stuck.** Blocked lists tickets that cannot start, each with the open ticket it waits on. A blocker you may not see is counted as "And N more blockers not shown here", never named.
- **See what to do next.** Next up lists open tickets that nothing blocks, nobody holds, and that have no open ticket under them, most urgent first. This is the same order Claude's own brief uses.
- **See dates.** Overdue and Due soon list tickets with their due dates.
- **See the projects.** Projects has one card for each open project: how much of its steps are done, and how many of its tickets are in each group above.
- **Open a ticket.** Every row shows the ticket's id, title, project, due date, status and when it last changed. Pressing a row opens its page.

Each group shows its first 25 rows and then "And N more". A group with nothing in it says so, such as "Nothing is blocked." The ticket list itself is in Views, from the Tickets entry in the menu.

## Example

In the morning you open Work. One agent holds the pump wiring ticket for another 20 minutes. Two tickets wait on you. One ticket is blocked on the wiring ticket, and Next up starts with a ticket due tomorrow.

## When something goes wrong

- **Offline or the server is down:** the first time, the page says "Cannot load the work overview" and tries again by itself. After a good load, the last answer stays on screen marked "Stale: cannot refresh", with its real age. Nothing is invented in its place.
- **A ticket is missing:** records that are people or private never appear here, and they are left out of every count.

The page asks again every 30 seconds while it is visible, and soon after any change.

## See also

- [Home](../web-screen/home.md): what changed since you last looked
- [Item](../web-screen/item.md): the page a row opens
- [Tickets](../web-screen/views.md): the full ticket list
- [claim](../mcp-tool/claim.md): how an agent takes hold of a ticket
