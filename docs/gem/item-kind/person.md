---
id: person
kind: item-kind
summary: Someone the system needs to know about, kept minimal and private, with the strictest care of any record
spec_hash: 56a88c7944d5f6c9
---

# person

A person (`PE-n`) is someone the system needs to know about, such as a neighbour, a contractor or a relative. Other people's data gets the strictest care, so a person has their own kind and as little data as possible. Use `tags` or a `relation` here, and do not put a person's details in a ticket or a note.

## Fields

| Field | What goes in it |
|---|---|
| `full_name` | Required. Their name, up to 120 characters. Sensitive. |
| `relation` | How they relate to the owner, up to 80 characters |
| `private_notes` | Private notes, in Markdown, up to 4096 characters. Sensitive. |
| `tags` | Up to 20 short labels |

The fields are called `full_name` and `private_notes`, not `name` and `notes`, because masking works by field name across every kind, and the plain names belong to assets, places and articles. Sensitive fields are kept out of logs and masked in text copies, and show as `•••` in reads. A person's id is also taken out of any list of rows an agent reads, and a status update may not name one.

FlynnOS never warns about a likely duplicate of a person, so a name does not end up in a warning. Do not use real people in test data.

## Example

```
{"op":"create","kind":"person","fields":{"full_name":"Sample Person","relation":"neighbour"}}
```

## See also

- [service](../item-kind/service.md): an outside service the system uses
- [asset](../item-kind/asset.md): a thing that belongs to someone
- [status_update](../item-kind/status_update.md): a note that may not name a person
