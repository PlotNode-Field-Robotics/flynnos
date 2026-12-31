---
id: recall
kind: mcp-tool
summary: Find where a past answer lives, with names resolved and the newest state
spec_hash: 1230c78c94591182
---

# recall

Writes: nothing, it only reads

Finds where an answer from the past lives, in one call: a Codex page, a decision, a rule, a ticket, a comment, a status update or a note. Use it when someone says "do it like we did for TABLE", "how did we", or "check the past status updates". It returns short passages, not whole items, and says what it searched, so you know whether to trust a miss.

Names are looked up first. `TABLE` is the device DV-4 and pulls in what links to it or names it; an all-capitals name only counts as written, so "table" in ordinary text is not the device (it is shown as a guess and not used). Codex pages count most and status updates least, because a status update only says that something happened.

## What it needs

- `query` (required): what to look for, in plain words.
- `intent`: `auto` (default), `general` or `procedure`. `procedure` puts the clearly relevant hits in the order Codex, decisions and rules, tickets and notes, comments, status updates. `auto` picks `procedure` for words such as "how to" or "like we did". `timeline` is the day view, below. `decision`, `precedent` and `current` are not built yet: they answer as `general` and say so in `note`.
- `kinds`: only these: `codex`, `decision`, `rule`, `ticket` (or one ticket kind such as `task`), `comment`, `status_update`, `note`.
- `entities`: names or ids the answer is about, resolved like names in the query.
- `since`, `until`: dates like `"2026-12-14"`, on the date each passage was recorded.
- `include_related`: follow links one hop from the named things (default true).
- `limit`: 1 to 50 hits, default 8.
- `budget_tokens`: 200 to 20000, default 1200. Hits past it come back as ids only, in `more`.
- `cursor`: the `next_cursor` of an earlier answer, for the next hits.
- `session`: your session handle, see [brief](../mcp-tool/brief.md).

## What comes back

- `resolved`: each name with its `id`, `kind` and `method` (`id`, `name`, `alias` or `guess`). A name that could mean several things is `ambiguous` with its `candidates`; they are never merged. A `guess` has `used: false`.
- `hits`: one per item, best passage first. Each has `ref`, `kind` (`comment` for a comment), `title`, `anchor` (a heading slug, `c12` for comment 12, `done-2` for the second item under Done in a status update), `excerpt` (300 to 400 characters; a code block always comes whole, or as a one-line note when it is very long), `recorded` (date), `state` (`current`, `closed`, `historical`, or `archived` for an archived note), `reason` (one line on why it matched), `related` (linked ids), `author` on a note (`flynn` for his own words, else the agent) and `outside_data` (true for text from an outside source, RL-52).
- `more`: hits past the token budget, as `ref` and `anchor` only.
- `coverage`: `kinds` searched, `passages` in the index, `matched`, `status_updates_matched`, `index_seq` and `ledger_head` with `index_current`, `truncated` and `next_cursor`.
- `next`: the exact [get](../mcp-tool/get.md) call for the top hit.

The index lives in memory. It is rebuilt when the ledger has moved since the last call, so an answer always matches the ledger head it read. The build runs after that read, so writes do not wait for it.

## A day, or a range of days

`intent: "timeline"` lists what happened, in order. `since` and `until` name the days: `since` alone runs to today, `until` alone is that one day, neither is today. Make `query` `day` for everything; any other words keep only the entries that hold all of them.

Each day lists the decision records first, then `said` (Flynn's words quoted in a comment, marked "from a comment"), status updates, tickets closed, tickets opened, and what PERISCOPE saw merged and go live. `entries` have `at`, `type`, `id` and `text`; `counts` says how many of each there are, and `next_cursor` gives the rest when the budget (4000 tokens unless you say) cuts it.

A `said` entry is matched by its shape, so it can be missed: the comment has `Flynn`, a date and time near it, and a quoted string, like `Flynn 2026-12-30 15:43: "..."`. A decision record is the firmer source. A ticket reopened and closed again shows only the last close.

### One part of each update

Add `part:done`, `part:decided`, `part:next`, `part:blocked` or `part:loops` to the query to get only the status updates, each with the text under that heading. `had: false` means the update has no such heading, which does not mean there was nothing: read it. A heading is a line that starts in bold, a Markdown heading, or the part's word and a colon, such as "Done since 13:40", "Next" or "Loops:"; other headings, such as "Sent back", are not parts.

```
recall {"query": "part:blocked", "intent": "timeline", "since": "2026-12-28", "until": "2026-12-30"}
```

## When it fails

- `invalid_argument` on `/query`: it is empty.
- `invalid_argument` on `/kinds/0` (or another position): not a kind recall searches. A kind sent with a capital or a space (`Task`, `task `) says `did you mean "task"`.
- `invalid_argument` on `/since` or `/until`: not a date like `"2026-12-14"`.
- `invalid_argument` on `/cursor`: not a cursor from an earlier answer.

## Example

```
recall {"query": "TABLE SD card"}
recall {"query": "how did we set up the Pi", "intent": "procedure"}
recall {"query": "day", "intent": "timeline", "since": "2026-12-30"}
recall {"query": "drive balance", "kinds": ["status_update"], "since": "2026-12-10"}
```

## See also

- [get](../mcp-tool/get.md): read the whole item a hit points at
- [find](../mcp-tool/find.md): list items by filters and exact words
- [history](../mcp-tool/history.md): who changed an item and when
