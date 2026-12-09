---
id: person
kind: item-kind
summary: item kind `person`
spec_hash: 56a88c7944d5f6c9
---

# person

A person (`PE-n`) is someone the system needs to know about, kept minimal and private. Their name and notes are sensitive fields: kept out of logs and masked in text copies. The field names are `full_name` and `private_notes`, not `name` and `notes`, because masking works by field name across every kind and the plain names belong to assets, places and articles.

Fields: `full_name`* (sensitive), `relation`, `private_notes` (sensitive), `tags`.

Example: `{"op":"create","kind":"person","fields":{"full_name":"Sample Person","relation":"neighbour"}}`

Why: other people's data gets the strictest care, so it has its own kind and is never used in test data.
