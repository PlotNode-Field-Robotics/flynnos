---
id: decisions
kind: web-screen
summary: Decisions: the register, read only, with Flynn's words kept apart from Claude's reading
spec_hash: f9f3dc768171d40f
---

# decisions

The decision register, at `/decisions` (All screens, then Decisions). It is read only: decisions are made in chat, and this screen shows what was written down.

- **The list:** every decision with its number, status and date, newest first. A box searches the titles and the text (every word you type must appear), and a status menu narrows it: decided, being discussed, suggested, rejected, withdrawn, recorded earlier, or superseded.
- **Superseded decisions stay.** One that a later decision replaced is greyed and marked, with a link to what replaced it. Nothing is hidden or deleted.
- **A suggestion is never a decision.** The status is written out in words: "A suggestion, not decided" and "Being discussed, not decided" are shown as such.
- **A decision:** the question, then **Flynn's exact words** in one block and **Claude's reading** in a separate block. The words are shown exactly as stored, with a label of who stands behind them: typed by Flynn, confirmed by Flynn, or "said in chat, relayed by Claude" (not confirmed yet). Then the options, the outcome, what it supersedes or amends, and its links. Everything is shown as plain text.
- Fields marked sensitive, and person records, are never sent to this screen.

Example: search "generator", open the decision, read his words, then see in the next block what Claude took them to mean.

Why: "what did I decide?" should be answered with his own words, and an agent's interpretation must never pass for them (RL-18, RL-19, RL-20). Every control is at least 44 px, and the screen has no write action at all.
