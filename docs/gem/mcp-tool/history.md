---
id: history
kind: mcp-tool
summary: Change history of one item, or the change feed
spec_hash: c13decb90a1a057e
---

# history

Writes: nothing, it only reads

Shows who changed what and when: one item's changes, several items' changes, or the feed of everything after a marker.

## What it needs

All arguments are optional. Use one of the three ways.

- `id`: one item. Its changes come newest first.
- `ids`: 1 to 50 items in one answer with one shared byte budget. Newest first for each. Do not send it with `id` or `since`.
- `since`: a marker such as `"m:120"` from `brief` or from the `marker` or `next_since` of an earlier answer. Every change after it comes oldest first, so you can follow the feed. With `id` it limits that item to changes after the marker. With none of the three you get the whole feed from the start. Instead of a marker you can send a date or a time in the home zone, such as `"2026-12-16"` (from the start of that day) or `"2026-12-16T09:00"` (an offset such as `-07:00` is allowed, as `t_local` shows it): it reads as the marker just before the first write at or after that time.
- `digest`: `true` sums up the feed instead of listing every entry: one row per changed item, with `since` or alone (not with `id`, `ids` or `before`). Good for "what changed since the last status update".
- `full`: `true` gives every text whole. Without it, an edit to a long text (300 characters or more on either side) comes as a diff: the field leaves `from` and `to` and shows under `text` with `from_chars`, `to_chars`, the `added` and `removed` lines (`cut: true` past 20 lines or 1,500 characters; `order_or_spacing: true` when only the order or spacing changed), and the row's `full` names the call that gives it whole.
- `before`: with `id` or `ids` (not with `since`), only entries older than this marker. Send the `next_before` of a cut answer to read further back.
- `limit`: 1 to 100, default 20. With `ids` it applies per item.
- `max_bytes`: 500 to 200000, default 24000.
- `session`: your session handle, see [brief](../mcp-tool/brief.md).

## What comes back

For `id` or `since`: `total`, `shown`, `entries` and `marker` (the ledger head now). Each entry has `seq`, `v`, `t` and `t_local`, `agent`, `session`, `op`, `changed` (field names), `receipt` and `id`. `reasons` is a list of strings and is left out when empty. A row written by an undo names what it undid. Claims and releases are entries too, on each item the claim held: `op` `"claim"` with `claim` (its `cl-` id) and the claim's `note`, and `op` `"release"` with `claim` and the reason as `reasons`. The owner ending someone's claim has `by: "owner"` and names the `holder`. Renewals are not shown, and neither are the short holds the server takes for itself. Comments are entries too, with `op` `"comment"`, their `comment` (the `cm-` id) and `body`: whole for one item or `ids`, cut to 300 characters in the feed (marked `body_cut`). A file's link rows have `op` `"attach"`, `"detach"` or `"revise"` (a new version of the same name) and `link.filename`. In the whole feed an upload is an entry too: `op` `"upload"` with `blob`, `filename`, `size`, `mime`, `agent` and `receipt`; the same bytes sent again under a new name leave their own entry, marked `reupload`. `id` may be a `blob:sha256:` id: that file's uploads, attaches and detaches. A link another item made to this one, and its removal, show in this item's history too: the same `link` or `unlink` entry with `from` (the item it starts at) and `inbound: true`.

With `digest` you get `digest: true`, `total`, `shown`, `items` and `marker`. Each row has `id`, `kind`, `subject`, `n` (how many entries), `ops` (each op name with its count, comments included), and when they apply `created`, `status` (`from` and `to`; only `to` for an item created in that time), `closed` (the resolution), `reopened` and `voided`. Rows come in the order of each item's newest change. Checkpoints are left out. A cut digest says `truncated`: raise `limit` or `max_bytes` for the rest (a later `since` would leave out the earlier changes of the items not shown).

Rows written together share a `seq` (a claim on several items gives one row per item), and a cursor is a `seq`, so a page never splits them: it ends before such a group, or, when the group is the page's first, holds all of it even past `limit` or `max_bytes`. An answer that was cut says `truncated` and gives its cursor. Oldest first (the feed, or `id` with `since`) gives `next_since`: send it as `since` next. Which to follow: `next_since` (the last entry shown) while the answer is cut; once it is not cut, `marker` (the head) is where the next call starts. One item newest first gives `next_before`: send it as `before` for older entries. For `ids` you get `items`, each with `id`, `total`, `shown`, `entries` and, when cut, `truncated` and `next_before`, and `voided` true for a voided item (its history still reads), plus `not_found` for ids that never existed and `omitted_ids` for items the budget could not fit, not even their newest entry: ask for those alone, with a larger `max_bytes` if needed.

## When it fails

- `not_found`: the item does not exist, or with `ids`, none of them do. Find the id with [find](../mcp-tool/find.md).
- `invalid_argument` on `/since` or `/before`: it is not a marker (or, for `since`, a date or time). Markers look like `"m:120"`. A `since` past the head (a marker never handed out) is refused too; `error.head` is the head now.
- `invalid_argument` on `/digest`: sent with `id`, `ids` or `before`.
- `invalid_argument` on `/before`: sent without `id` or `ids`, or with `since`.
- `invalid_argument`: `ids` combined with `id` or `since`, or a `max_bytes` too small for that many ids (the message gives the minimum).

## Example

```
history {"id": "FT-12", "limit": 5}
history {"id": "FT-12", "limit": 5, "before": "m:5733"}
history {"since": "m:120", "limit": 50}
history {"since": "2026-12-16T09:00", "digest": true}
history {"ids": ["FT-12", "FT-13"], "limit": 3}
```

## See also

- [get](../mcp-tool/get.md): `view: history` gives the last 20 changes inside a read
- [brief](../mcp-tool/brief.md): where markers come from
- [apply](../mcp-tool/apply.md): each write returns a receipt
