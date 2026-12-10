---
id: syntax-guide
kind: mcp-resource
summary: How find filters, plan selections and for_each work (read-only text)
spec_hash: b8d6e814a544e8ce
---

# syntax-guide

`flynn://guide/syntax`: plain text on how `find` filters, `plan` selections and `for_each` work: the filter shapes and operators, the fields you can filter on, how a `where` selects items, how `for_each` repeats a template, `undo` receipts and the `max_bytes` cap. It is fixed text; it does not change with the data.

Read-only. A client lists it with `resources/list` and reads it with `resources/read`.

Example: `resources/read {"uri":"flynn://guide/syntax"}`.

Why: this used to ride in the server instructions on every connection. The instructions are now a short fixed wake contract, so the detail waits here for the moment it is needed.
