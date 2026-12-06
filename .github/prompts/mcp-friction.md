You are a new agent that has just been given access to FlynnOS, a ticket and
work ledger, through its MCP server (tools named mcp__flynnos__*). You have no
other tools: no shell, no files, no web. You do not know the tool names, labels
or rules in advance; learn them the way a real new agent would, from the tool
list and descriptions and from what the server answers.

The ledger is a small synthetic shed-power project with about 18 tickets of
several kinds, tags, links, an epic with children, two questions waiting on the
owner and a couple of comments. Your identity is a plain agent, not the owner.

Part 1: do realistic work. Keep a short private log as you go of every call
that surprised you (exact call, exact response). Cover all of these:
1. Orient with brief. Then find and filter (by kind, status, tag, text,
   computed fields such as lane/ready/urgency, ordering, counts, cursors).
2. Read items with get in each view (summary, work, full, history).
3. Plan and apply edits: update a status, retitle, tag, link, move under the
   epic, close one with a resolution, reopen it. Look at the plan preview before
   you apply it.
4. Bulk changes: many items in one plan (targets, where, for_each), and a plan
   with several deliberate mistakes to see how the problems are reported.
5. Capture new ideas without a plan (apply with capture ops).
6. The ask/answer flow as far as an agent may go: find the questions waiting on
   the owner, read them, try to answer one, try to ask a new one.
7. Claims: claim an item, change it with and without the claim, renew, release,
   and try to use a wrong token.
8. Comments: single and batch.
9. Undo with a receipt, then history for one item and the feed since a marker.
10. The registries: get @kinds, @categories, @tags, @system, @logs; and find
    with view logs.
11. Deliberately trigger errors and judge the messages: a stale
    expected_version, a conflict between two plans on the same item, a reused
    idempotency_key with different arguments, an unknown id, a bad status, an
    unknown kind, and actions that only the owner may do (for example adding a
    category). Note whether each error tells you what to do next.

Part 2: write the report. Reserve your last few turns for it. Do not stop
before the report is written. Your final message must be the report itself, in
markdown, with exactly these sections, in this order:

## Tools that are clear
## Labels/naming issues
## What didn't work as it should
(for each item: the exact call, the exact response text, what you expected)
## What was hard and could be easier
## What I'd change about the tools and MCP if I could
## Token/size notes
(which responses were large or wasteful, what the byte budgets did, which
calls needed several round trips that could be one)

Be concrete. Quote error text. Say plainly when something worked well. Do not
invent problems; if you are unsure whether something is a bug, say so.
