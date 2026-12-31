---
name: decision-round
description: Runs a decision round with Flynn as small plain yes/no questions, about five at a time, each with the agent's recommendation and every external reviewer's position, and records his exact words apart from the agent's reading. Use when choices are waiting on Flynn and he is ready to decide, and when recording what he decided.
metadata:
  flynnos-catalogue: desk worker
---
# Decision round

Rests on: RL-1, RL-2, RL-4, RL-5, RL-6, RL-13, RL-17, RL-18, RL-19, RL-93, F-057.3, F-063.4, F-064.2; record shape from the `decision` kind (`get @kinds`).

Only Flynn makes decisions (RL-19). An agent's idea is a suggestion and is labelled one.

## Before you start

- Is he brainstorming? Then do not push decisions (RL-4). Do not make question tickets unless he asks; wait.
- Is it already decided? Look in the brief and `find` the decision records first. Do not re-raise a closed question (RL-13). If new facts reopen it, say what changed and ask once.
- Is the build waiting on it? Never build ahead of his decisions (RL-5).

## Ask

1. **About five questions per round** (RL-2), most blocking first. Carry the rest to the next round.
2. **One small yes/no each**, in plain words, explained like he is five (RL-1): what it is, what changes if yes, what changes if no. Short turns, compact.
3. Under each question, in this order (template in [reference.md](reference.md)):
   - your **recommendation** (yes or no, with one reason), labelled as yours;
   - each external reviewer's **position** (a line, labelled by reviewer; see `external-review`). If none was asked, say "no external review" rather than leave it out.
4. Number them so he can answer "1 yes, 2 no, 3 yes". Do not hide a tradeoff to make a yes likely.

## Take the answer

- If an answer is unclear, do not guess: ask again about that one only (RL-6).
- If it is a yes with a change ("yes but ..."), restate the changed version as a new yes/no before recording it as decided.
- Something he wants to be reminded of later (F-063.4): make a ticket that says when to raise it again (RL-93), and remind him as late as possible before it blocks.

## Record, in the same session (RL-17)

One decision record per question, through `plan` and `apply` under your own name:

- `words`: his **exact words**, copied, never edited, never trimmed to fit (RL-18, RL-19). `words_label`: always `relayed` when you write it, even if he typed the words to you. Only Flynn writes `owner` or `owner_confirmed`, and a write from anyone else is refused (RC-012); his confirmation upgrades the label (RL-18).
- `reading`: your interpretation, kept apart from `words`.
- `options` (what was on the table), `question`, `outcome`, the date (`decided_at`), and a `supersedes` link to any decision it replaces.
- A decision an agent drafted from a reviewer or a relay stays `proposed` until Flynn says yes (F-064.2).
- Then do what he decided and not the "no" ones. Close or update the tickets and waits the round settled.

Quote his words in your reply only as quotes, and name the record by its id (the permanent-link line in `capture` applies).
