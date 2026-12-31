---
id: now
kind: web-screen
summary: What waits on you, then who is doing what and why each one is waiting, with stuck ones in red
spec_hash: a518b395915a8140
---

# now

Address: `/now`

Now answers "what is happening, and what is stuck" in one look, without asking anyone. The board only reads: nothing on it changes a ticket. Open it from Now under More in the side menu. The Portal does not open on it unless you pick it as your start page.

## What you can do

- **See what needs you.** "Waiting on you" counts what waits for you, the same list Home and Work show, says how many tickets your answers free, and lists each one. Proposed rules and procedures add one row, such as "3 rules wait for your yes", which opens them on Home. A question you parked or put off is not counted. Clearing a notice does not change this count.
- **See who is working.** Working has one row for each session: the ticket it is on, its role and model, when it last changed something and what it holds.
- **See why something is not moving.** Each row says what it waits for, since when, and what happens next: you, another ticket, tests, a review, a merge, going live, a device job, a helper, or a set time.
- **Spot what is stuck.** A red row waits on nothing, or waits on something that is already done. A row that waits on nothing says what is known, such as "No news for 3 hours". Red rows are listed first.
- **Open a ticket.** Pressing a row opens its ticket.

## Said today

What agents recorded you as saying, newest first: the time, the ticket, the question, what you chose, whether that was what was advised, and your words.

- **Yes, I said that** confirms one line. **Wrong** marks it disputed.
- **Yes to all** confirms every unanswered line at once. It shows when there are two or more. A line that arrived in the last 3 seconds is left out and stays listed, so a tap does not cover a line you had no time to read.
- A line with characters you cannot see writes them out as `<U+XXXX>`, says why, and takes no yes: only **Wrong**.
- Being signed in is enough. There is no passkey prompt.
- Your words are shown whole. Long words or a long question are folded: press **Show all** before you can say yes to that line. **Yes to all** leaves folded ones out.
- If there is no clear answer, tap again: it is saved once.
- A line you have not answered stays until you do. A judged one stays for the rest of that day. At most 100 show at once.
- An answer covered by a standing yes is listed too, with only **Wrong**.
- Each answer is its own line.

## Example

You open Now and see "Waiting on you: 1", which frees 3 tickets. Below it, one builder has waited on tests since 2 hours ago. A red row says "No news for 3 hours": that session stopped with no reason, so you ask about it.

## When something goes wrong

- **Offline or the server is down:** the first time, the page says "Cannot load what is happening now" and tries again by itself. After a good load, the last answer stays on screen marked "Stale: cannot refresh".
- **A ticket is missing:** records that are people or private never appear here, and they are left out of the counts.

The page asks again every 30 seconds while it is visible, and soon after any change.

## See also

- [Work](../web-screen/work.md): tickets by group, per project
- [Home](../web-screen/home.md): what changed since you last looked
- [now](../registry/now.md): the same board as agents read it
