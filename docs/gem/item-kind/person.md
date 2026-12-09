---
id: person
kind: item-kind
summary: item kind `person`
spec_hash: 06178636aa9de820
---

# person

A person (`PE-n`) is someone the system needs to know about, kept minimal and private. Their name and notes are sensitive fields: kept out of logs and masked in text copies.

Fields: `name`* (sensitive), `relation`, `notes` (sensitive), `tags`.

Example: `{"op":"create","kind":"person","fields":{"name":"Sample Person","relation":"neighbour"}}`

Why: other people's data gets the strictest care, so it has its own kind and is never used in test data.
