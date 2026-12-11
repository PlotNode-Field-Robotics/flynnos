---
id: loops
kind: web-screen
summary: Checkpoints and open loops per project: the latest checkpoint and the open loops with their ages, read only
spec_hash: 553a5ec8a2c4d934
---

# loops

Where each project stands and what is still owed, at `/loops` (All screens, then Checkpoints and open loops). Read only: nothing here writes, and a loop is closed or handed back in chat.

- **Per project:** the latest checkpoint (what was done, decided, what is next, what is blocked, who wrote it and how long ago, and how many it has written in all) and the project's open loops, oldest first. Each loop shows how long it has been open, who owes it, and links to its record. A loop about a step or stage shows under that project, with an "About" link to the item.
- **No project:** the last group holds loops and a checkpoint that name no project.
- **Links:** every row goes to `/i/<ID>`, the permanent address of that record.
- **Out of date:** if the server cannot be read, the page says so. It keeps the last answer greyed out and says when it was read, with a Try again button. If nothing was ever read, it shows nothing. It never shows a count or an age it did not get from the server.
- **Left out on purpose:** text in a field the record marks sensitive is dropped, person records are never shown, and a loop about a person is left out whole. Any line, summary or loop text that contains a person's id (like PE-12) is dropped. A person named in plain words with no id cannot be caught mechanically, so keep names out of loop and checkpoint text.

Example: a morning check. The shed project says "Walls are up, roof next", blocked on timber, with one loop open four days that the owner owes. Tap the loop to read it.

Why: "where are we" should be answerable without opening a chat (F-057.2), and a promise made in a chat should stay visible, with its age, until someone closes or hands it back.
