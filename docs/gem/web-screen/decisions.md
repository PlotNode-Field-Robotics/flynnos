---
id: decisions
kind: web-screen
summary: Read what Flynn decided, with his exact words kept apart from Claude's reading of them
spec_hash: f9f3dc768171d40f
---

# decisions

Address: `/decisions`

Decisions is the register of what was decided. Open it when you ask "what did I decide about this?". It is read only: decisions are made in chat, and this screen only shows what was written down.

## What you can do

- **Browse.** Each row shows the number, a status, the date and the title. A line says how many decisions there are, and "the newest are shown" if the list was cut.
- **Search.** The box Search decisions takes a word, a number or a title. Every word you type must appear in the title or the text.
- **Filter by status.** The Status menu has All statuses, Decided, Being discussed, Suggested, Rejected, Withdrawn, Recorded earlier and Superseded.
- **Trust the status.** A suggestion is never shown as a decision: the row says "A suggestion, not decided" or "Being discussed, not decided". A decision that a later one replaced stays in the list, greyed, marked Superseded, with "Replaced by" and a link.
- **Open one.** You get the question, then "Flynn's exact words" as one block, and "Claude's reading" as a separate block. The words are shown exactly as stored, with who stands behind them: typed by Flynn, written by an agent and confirmed by Flynn, or "Said in chat, relayed by Claude. Flynn has not confirmed these words yet." Then come the options, the outcome, what it supersedes or amends, and its links. All Decisions goes back to the list.
- **Follow what it names.** Ticket ids, decision ids and web addresses in an open decision are links. The words themselves are not changed.

Fields marked sensitive and person records are never shown here.

## Example

You search "generator" and open the decision. You read his words first, in their block. Then you read in the next block what Claude took them to mean, and see that it is Claude's reading and not his.

## When something goes wrong

- **Offline or no answer:** the list says "The decisions could not be loaded. Check the connection and try again." An open decision that cannot be loaded says so too.
- **No match:** the list says nothing matched. Clear the search or choose All statuses.
- **A number that does not exist:** the page says "Not found" with Back to the list.

## See also

- [Item](../web-screen/item.md): open a record a decision links to
- [Search](../web-screen/search.md): find tickets
- [decision](../item-kind/decision.md): the record kind
