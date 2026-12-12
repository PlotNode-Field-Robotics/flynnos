---
id: status_update
kind: item-kind
summary: item kind `status_update`
spec_hash: f560688015aef2c3
---

# status_update

A status update (`SU-n`) is a short, high-level note of what was done since the last one, like the status updates of a GitHub project. It is a kind inside the `checkpoint` record type, with its own counter.

Fields: `title`* (one line, at most 200 characters), `body`* (Markdown, at most 4000 characters), `health` (`on_track`, `at_risk`, `off_track`, `complete`), `items` (up to 30 ids it is about; never a person). There is no date or author field: the time is the write's own time and the author is the writer.

When Flynn says "update status", Claude writes one that covers what happened since the newest. The brief's `status_updates` gives that one's text and its `newest_marker`; `history` or `brief` with it as `since` lists what changed after it.

Writing one takes one call, with no plan (it stands alone, so it cannot conflict with another writer):

`apply {"ops":[{"op":"create","kind":"status_update","fields":{"title":"Shed wired","body":"- Panel in\n- Pump next","health":"on_track","items":["FT-1"]}}],"idempotency_key":"k-status-0001"}`

Read them newest first: `find {"queries":[{"kinds":["status_update"],"order":"-id"}]}`. Flynn reads them on the Portal under Recent changes.

A wrong one is corrected with a normal `update`, or taken away with `void`. The time and the author stay those of the first write, the correction shows who made it, and the history keeps every version. They are not tickets and are not in any ticket list.

Why: the raw change log shows every machine batch, which tells a person nothing. A few lines written for him, with a date on them, show that things move, and a new session reads the same lines to catch up.
