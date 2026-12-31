---
id: item
kind: web-screen
summary: One ticket or record on its own page, where you read it, change it in place, comment, link and attach files
spec_hash: 9fdf4dff72bbc321
---

# item

Address: `/i/<id>`

The item page shows one record at an address that never changes, so you can keep or share it. Open it by pressing any id in the Portal, from Search, Work, Home or the ticket list. You can read every kind of record here. You can change tickets (`FT-n`) and assets (`AS-n`): an asset has Edit, photos and files, and links to tickets, articles, other assets and devices. Other records are read only. Codex articles open in their own reader, where Connected can link an asset to the article or unlink one.

## What you can do

- **See where it stands.** The strip at the top has the id, the kind, `closed` if it is, who made it ("Flynn", or "Agent" or "Outside" with the name), and a hold chip if an agent has claimed it. At the right, a word says Saved, Editing, Saving, Not saved or Not confirmed.
- **Change the title.** Click it and type. The title is at most 80 characters and cannot be empty.
- **Change a field.** Click the value. The fields you can change are status, priority, category, tags, due, start, planned, waiting on and the description. Kind is changeable too, among the ticket kinds. Other fields of a kind, such as a bug's repro, are shown but not editable here. Add field lists those that are not set yet. A list value saves as soon as you pick it.
- **Close or reopen.** Close ticket finishes the ticket in the kind's own done status. Reopen brings it back to an open status.
- **Read the connections.** Under the title, a ticket says what blocks it, and which parent it is part of. In descriptions, comments, notes and other long text, record ids (`FT-`, `CDX-`, `RL-` and the rest) and web addresses are links.
- **Read a record.** A decision, status update, device or asset shows labelled facts in plain words, with linked records by title where known. What the record is kept by (session ids, hashes, switches that are off) is folded under Details.
- **Use the tabs.** Activity has the comments and the changes to status, priority, tags, kind and description, oldest first. Links shows the parent, the children (an epic lists its own above the tabs, with how many are done and the closed ones folded) and the links, with Add link and Set parent epic or Change parent epic; a closed ticket can only drop links. Files has Add file (or drop files on the page, up to 25 MB each), Read and Remove. History is every change and comment, newest first.
- **Comment.** The box at the bottom takes a note and sends it with Comment or Cmd+Enter. A comment shows as you typed it, spaces and line ends included; only **bold**, `code`, fenced blocks and links are read, and a link whose words differ from its address shows the site it goes to. Comments are never edited later.
- **Open the more menu** (the three dots). Copy link copies the address. Hand to Claude, on an open ticket that is not an idea, sends Claude a note about it; the next brief lists it as waiting.

A value with a dotted underline was written by an agent and is not confirmed yet. Accept or reject it in Review.

A question that waits for you shows a card with its choices and the agent's recommendation. Pick a choice, or write your own words (press Something else… when there are choices), then press Answer with Face ID / Touch ID and pass the passkey check. The page says whether the answer was saved. The Close ticket button and the Answered status take you to this card and send nothing. On other tickets, picking a finished status asks you to confirm with its own button, then closes the ticket, and picking an open one reopens it. Between done and canceled it is reopened and closed again in one change. Dropped on a question also asks for a short reason, then closes it without an answer. If a question closes before your own words are sent, they stay on the page to copy.

A Codex article has a Pin or Unpin button beside History. It first shows what you are pinning: the title, the version, and who last changed the text and when. Then press the Face ID / Touch ID button and pass the passkey check. A pinned article carries a Pinned mark, and every agent reads it first. If an agent changed its text after you pinned it, the page says "changed since you pinned it, by" and the agent; unpin and pin it again to clear that. If the text changed meanwhile, nothing is pinned and the page reloads. Offline, the button is off.

Forget this file deletes one stored file for good. Open More beside a file on the Files tab; on a Codex article, More is under each file in Files and each older version, and pictures are listed under Picture files. A sheet shows the names (or a note about them), type, size, who uploaded it and when, and every place the file is used, comments included, live and removed; hidden uses are only counted. A file a confirmed rule or a live procedure needs says so and has no button. Otherwise tick "I understand this cannot be undone", press Forget it with Face ID / Touch ID and pass the passkey check. It cannot be undone: the name, notes and fingerprint stay in the history, older backups and downloaded copies still hold the file. If the uses changed meanwhile, nothing is deleted and the sheet shows them again. Afterwards the row says Forgotten by Flynn and the date. Files that are not attached to anything have their own list on the [Codex](../web-screen/codex.md) page.

A rule or procedure that is proposed shows a Waiting for your yes card: the whole text (every file, for a procedure) and what it replaces. For a rule it also shows every field the yes covers, when it goes live among them; what a rule says it replaces is the agent's own words, and the old rule stays live until you retire it. For a procedure it shows the work it is named for. Press Confirm or Reject with Face ID / Touch ID and pass the passkey check. It confirms exactly the version on screen; if it changed meanwhile nothing is written and the new text is shown first. A text with hidden characters, or a file that cannot be shown in full, has Confirm off. Reject removes the proposal; something confirmed before cannot be rejected here.

A live rule has a Retire this rule button. It says what happens (agents stop following it, the text stays on record), and you choose what replaces it: another live rule, or a decision you decided yourself. Each choice says who wrote it; a safety rule replaced by something weaker or narrower says so. A rule whose text says it replaces this one is already chosen. A safety rule shows one more warning. Then press Retire with Face ID / Touch ID. A rule that says it replaces a rule that is still live says so, with a link to retire the old one; confirming never retires by itself.

## Example

You open `/i/FT-21`, a bug. You press the status, pick Fixing, and the strip says Saving, then Saved. You then type "Reproduced on the second try" in the box and press Comment.

## When something goes wrong

- **Someone changed it first:** a save is checked against the version you read. If the ticket moved on, the page reloads it, says "Someone else changed this ticket since you opened it" and saves nothing. What you typed stays in the box.
- **The server refuses a value:** the page says what the server said, followed by "Nothing was saved."
- **Offline or no answer:** an item that cannot be read says "Cannot read this item right now". Reload to try again. If a later refresh of the item on screen fails, it stays, with what you typed, under "Could not refresh. This is what was last read." Nothing is shown as saved until the server has said so.
- **No clear answer to a save:** if the answer is lost or the server errors, the page says it is not known whether it was saved. Trying the same thing again does not write it twice.
- **No such item:** "Not found", with a link to Search.

## See also

- [Search](../web-screen/search.md): find an id
- [Work](../web-screen/work.md): open tickets by group
- [task](../item-kind/task.md): the fields and statuses of a ticket
- [update](../plan-op/update.md): the change a field edit makes
- [close](../plan-op/close.md): the change Close makes
