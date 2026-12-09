---
id: open_loop
kind: item-kind
summary: item kind `open_loop`
spec_hash: 7db346a4247957cb
---

# open_loop

An open loop (`OL-n`) is something owed that nobody has finished: a question to answer, a thing to check, a reply to wait for.

Fields: `text`* (at most 300 characters), `owes` (who owes it: `owner`, `agent:<name>` or a note), `from_session`, `item` (the item it is about, any record id including a procedure `PRC-n`), `due`, `state` (open, closed, handed_back; default open), `closed_note`.

Example: `{"op":"create","kind":"open_loop","fields":{"text":"Check the charger after the storm","owes":"owner"}}`

Why: promises made in a chat are lost when the chat ends; a loop keeps them where the next session will see them.
