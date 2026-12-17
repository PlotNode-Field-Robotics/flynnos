---
id: note
kind: item-kind
summary: A loose note, Flynn's own or an agent's for him, that any item can link to
spec_hash: 9f4b5026acb11517
---

# note

A note (`NT-n`) is a piece of loose thinking: a shop idea, a buy list, a "remember this". Flynn writes his own, and an agent may write one too, always shown as the agent's. Any item can have notes about it: a ticket, a Codex article, an asset, a device, another note. Notes have tags and no folders. A note is its own record type, so it is not a ticket and is read with its kind named.

## Fields

| Field | What goes in it |
|---|---|
| `title` | One line, up to 200 characters. Optional: when it is empty, the first line of the body stands for it. |
| `body` | Required. The note in Markdown, up to 64 KiB. `- [ ]` and `- [x]` are tick boxes. It may not be blank. |
| `tags` | Up to 20 labels. There are no folders. |
| `pinned` | `true` keeps it at the top of the list. Only Flynn pins or unpins one. |
| `archived` | `true` hides it from the list. Nothing is ever deleted from the ledger. |
| `for` | `flynn` on an agent's note written for him, so it shows in his own list as well as under agents. It is still shown as the agent's. |
| `label` | How the words got here: `owner` (Flynn typed them; only Flynn writes this) or `relayed` (an agent wrote down what he said in chat). |
| `source` | Where it was written: `portal`, `capture` or `mcp`. Only Flynn writes `portal` or `capture` (RC-053); an agent's note says `mcp`. |

`author` is not a field anyone sends. The server works it out from the write that made the note: `flynn` when Flynn wrote it (the owner, or Flynn signed in on the Portal), else the name of the agent that wrote it. An agent whose name is spelled like Flynn's shows as `agent:flynn`. A create or update that sends `author` is refused with `author is set by the server`. Reads show it next to the fields, and `get @kinds` lists it under `computed`. The time is the write's own time.

## Links

A note links with the usual link types: `about` (what the note is about, any item and any number), `references` (mentioned in passing), `relates`, and `sparked` (a ticket that was made from the note). A ticket's own `about` still points only at an asset or a place. Photos and files are attachments, as on a Codex article.

## Example

```
{"op":"create","kind":"note","fields":{"title":"Shed idea","body":"- [ ] measure the wall\n- [ ] buy hooks","tags":["shed"],"for":"flynn","source":"mcp"},"links":[{"type":"about","to":"FT-201"}]}
{"op":"update","id":"NT-3","expected_version":"v:1","set":{"tags":["shed","shop"]}}
```

Read them with `find {"queries":[{"kinds":["note"]}]}` or `get {"ids":["NT-3"]}`.

## Reading and quick notes

- `find` takes two note filters. `about` takes an item id and gives the notes about it: `{"kinds":["note"],"filter":{"about":"FT-201"}}`. `author` takes `mine` (Flynn's own notes), `agents` (every agent's note) or one agent's name. Each row shows its `author`.
- Every `get` of an item, in every view, carries `notes`: the id, title (or the first line of the body) and author of each note about it, with `for` and `archived` when set. A note by `flynn` holds Flynn's own words. Past 20 notes, `notes_more` gives the find that lists them all. A note's own read shows its `author`.
- A quick note in one call, with no plan: `apply {"ops":[{"op":"capture","as":"note","body":"buy hooks","for":"flynn"}]}`. `subject` stands for `body` when no body is sent; `title`, `tags` and `for` may be added. The default capture is still an idea ticket. Links come after, with a `link` op (plan, then apply).

## Make a ticket from a note line

One plan makes the ticket and links it back; the note's text is not touched, byte for byte:

```
{"op":"create","kind":"task","as":"$t","fields":{"subject":"fix the gate latch","origin_note":"NT-3"}}
{"op":"link","from":"NT-3","type":"sparked","to":"$t","anchor":{"quote":"- [ ] fix the gate latch"}}
```

The `sparked` link's anchor quotes the line, so the Portal can draw a "→ FT-n" marker beside it without writing into the note. An agent does this when Flynn asks, or says in its own note when a line looks like a to-do (a suggestion, never silent).

## Who may change what

Flynn's own words are never edited (RL-18). On a note Flynn wrote, anyone else's change of `title` or `body` is refused with rule RC-050, and so is a kind change or a void, since either would take his words out from under the guard:

```
not_permitted: Flynn's own words are never edited (RL-18): only Flynn changes the title or body of a note he wrote, or retypes or voids it
fix: leave his note as it is: write your own note about it (a note with an about link to it), or add tags or links to it
```

The refusal's `legal_next` carries that fix. An agent may still add or change tags, set `archived` and `for`, and add links to his note. It may also tick or untick a box in his note with the [tick](../plan-op/tick.md) op: only the box's mark changes, so no word of his is edited, and RC-050 lets a body change through only when every difference is a box's mark. To say something about it, an agent writes its own note with an `about` link to his. Writing the same words again is not a change. Only Flynn pins a note (RC-051) and only Flynn writes or changes an `owner` label (RC-052) or a `portal` or `capture` source (RC-053).

An agent's note is anyone's to change: its writer, another agent, or Flynn. Its author stays the agent that wrote it. Every change is a ledger entry, so every note keeps its full history.

## See also

- [mark](../item-kind/mark.md): Flynn's notes on a GEM page, kept apart from the page
- [article](../item-kind/article.md): a Codex page, for knowledge that is kept and checked
- [create](../plan-op/create.md): how a note is made
- [update](../plan-op/update.md): how a note is changed
- [link](../plan-op/link.md): how a note is linked to an item
- [tick](../plan-op/tick.md): tick a box in a note
- [find](../mcp-tool/find.md): how notes are read
