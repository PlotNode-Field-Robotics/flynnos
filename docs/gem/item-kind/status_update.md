---
id: status_update
kind: item-kind
summary: A short, high-level note of what was done since the last one, written for Flynn to read
spec_hash: 3a575c67a70178ba
---

# status_update

A status update (`SU-n`) is a short, high-level note of what was done since the last one, like the status updates of a GitHub project. When Flynn says "update status", Claude writes one that covers what happened since the newest. Use a `checkpoint` for a note that lets a session pick up work, not for Flynn to read. A status update has its own counter and is not a ticket, so it is in no ticket list.

## Fields

| Field | What goes in it |
|---|---|
| `title` | Required. One line, up to 200 characters. It may not contain a line break. |
| `body` | Required. Send it even with `from_m` and `to_m`: nothing draws a body from a range yet, so an update without one shows as a title only (it is accepted when both are given). What was done since the last one, in Markdown, up to 4000 characters. It may not be blank. |
| `health` | How the work stands: `on_track`, `at_risk`, `off_track` or `complete` |
| `items` | The ids it is about, up to 30: tickets, assets, places, articles, projects, stages, steps, decisions, rules, instructions, procedures, checkpoints, open loops, services and devices. Never a person. |
| `from_m` | The first marker the update covers, a whole number |
| `to_m` | The last marker it covers, not before `from_m` |
| `judgement` | The writer's own view, up to 600 characters |

There is no date or author field. The time is the write's own time and the author is the writer.

## Writing and reading

Writing one takes one call, with no plan, because it stands alone and cannot clash with another writer. Read them newest first with `find {"queries":[{"kinds":["status_update"],"order":"-id"}]}`. The brief's `status_updates` gives the newest ones, with the text of the newest in full and its `newest_marker`. `history`, or `brief` with that marker as `since`, lists what changed after it. Flynn reads them first on the Portal's Recent changes screen.

A wrong one is corrected with a normal `update`, or taken away with `void`. The time and author stay those of the first write, the brief shows who edited it, and the history keeps every version.

## Links made from the text

Saving a status update links it to what its title, body and `items` name: every `FT-`, `CDX-`, `SU-`, `OL-` and `F-` id of an item that exists gets a `references` link, and "Follows SU-n" gets a `follows` link. So a ticket's links list the updates that mention it. The text is never changed.

- An id inside a code block, inline code or a web address is not read.
- One update links at most 40 items: the followed update first, then in the order written. Past that the save warns `links_capped` and the rest are not linked.
- Editing the text adds the new links and removes those it made for ids no longer named. A link a person or agent made with `link` is never removed this way.
- A link made from text is marked: `meta` on `get`'s `links` and `linked_from`, "(mention)" in the Portal. `get` lists every recorded link in `linked_from` and the newest 20 mentions; `linked_from_text` then says how many there are and the `find` that lists them. A link filter takes `"from_text": true` or `false` to ask for one sort. Codex usage counts and the staleness check leave mentions out, and `apply` answers with `text_links`: how many, and the first few ids.
- Inside a longer name is not a mention: a branch such as `claude/FT-1-x` or `FT-1-x` links nothing.
- A link made from the text that you remove with `unlink` stays removed, on later edits and on a backfill, while the text keeps naming the item. Taking the id out and writing it again links it again.
- Voiding the update, or an item it names, hides these links with it: they are not listed as dangling, and they are there again if the void is undone. They never stop the undo of a create.

## Example

```
{"op":"create","kind":"status_update","fields":{"title":"Shed wired","body":"- Panel in\n- Pump next","health":"on_track","items":["FT-1"]}}
```

## See also

- [checkpoint](../item-kind/checkpoint.md): a note for the next session
- [changes](../web-screen/changes.md): where Flynn reads them
- [create](../plan-op/create.md): how to write one
