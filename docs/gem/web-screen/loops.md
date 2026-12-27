---
id: loops
kind: web-screen
summary: For each project, the latest checkpoint and the promises still open, with how long each has waited
spec_hash: 553a5ec8a2c4d934
---

# loops

Address: `/loops`

Checkpoints and open loops shows where each project stands and what is still owed. A checkpoint is a short note on a project's progress. An open loop is something promised or to check that nobody has closed. It is read only: a loop is closed or handed back in chat, never here. Open it from All screens.

## What you can do

- **Read a checkpoint.** Each project shows its latest one: a summary, then Done, Decided, Next and Blocked lists for those that have lines. A line under it says its id, who wrote it, how long ago, and how many checkpoints the project has in all. A project with none says "No checkpoint has been written yet."
- **Read the open loops.** Under "Open loops, oldest first", each shows its id, its text, "Open" and how long, and who owes it ("Owed by Flynn", "Owed by" an agent, or "No owner named"). A loop about a step or stage also has an "About" link to that item. If there are more than listed, it says "And N more, newer than these."
- **Open a record.** The project name, the checkpoint id and every loop open that record's page.
- **Follow what a loop names.** A ticket id, decision id or web address in a loop's text is a link of its own.
- **How a record finds its project.** One that names a project keeps it. A checkpoint that names none goes to the project that more than half of everything it names, and its session wrote, belongs to; anything with no known project counts against. An item belongs to a project when it sits under it, a step of the project tracks it, or the project has the same name as its category's area (FlynnOS tickets and a project called FlynnOS). Older records are shown this way too, without being changed, and stay there after the project is closed.
- **Find the rest.** The last group, No project, holds the checkpoints and loops whose project cannot be told.
- **Check how fresh it is.** A line says how many open loops there are and how long ago the page read them. It reads again every minute while you look, and when something changes.

Text in a field marked sensitive is left out, person records are never shown, and a loop about a person is left out whole. A line that contains a person's id is dropped. A person named in plain words cannot be caught, so keep names out of loop and checkpoint text.

## Example

You check in on the morning. The shed project says "Walls are up, roof next", with Blocked: "Waiting for timber". One loop has been open 4 days and is owed by Flynn. You press it and read the record.

## When something goes wrong

- **Offline or the server is down:** with an earlier answer, the page says "Cannot read the latest. This is out of date: last read" and when, keeps the old answer, and offers Try again. With none, it says "Cannot load checkpoints and loops. Nothing is shown because nothing has been read." It never invents a count or an age.
- **No projects:** the page says "There are no projects yet."

## See also

- [Item](../web-screen/item.md): the page a loop or checkpoint opens
- [Home](../web-screen/home.md): open loops in the day's overview
- [open_loop](../item-kind/open_loop.md): the record behind a loop
- [checkpoint](../item-kind/checkpoint.md): the record behind a checkpoint
- [close_loop](../plan-op/close_loop.md): the change that closes a loop
