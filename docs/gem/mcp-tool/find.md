---
id: find
kind: mcp-tool
summary: Find items: filters plus text, compact rows
spec_hash: e34dc0dcbc263f82
---

# find

Writes: nothing, it only reads

Searches and counts items by kind, state, filter or words, and returns short rows. One call can hold up to ten queries that share one size budget.

## What it needs

- `queries` (required): 1 to 10 query objects. Each one takes:
  - `text`: words, at most 200 characters. Every word must appear (any case, and as part of a longer word) in the id or a text field of the item, so `log` finds `login`. Quotes and `OR` are plain text, not syntax: there is no phrase or either-or search, so use `filter` for that. Sensitive fields are never searched.
  - `kinds`: up to 10 kind names. An unknown kind is refused and the message lists the real ones. Without it, only the kinds that are listed in rows are searched, and a plain text search (no `filter`) also leaves out Codex articles, counting them in `other_kinds`. Records such as rules are found by naming their kind.
  - `state`: `open` (the default), `closed` or `any`. With a `touched` filter the default is `any`.
  - `filter`: an object keyed by field names, such as `{"status":{"in":["doing","review"]}}`. The operators are `eq`, `ne`, `in`, `lt`, `lte`, `gt`, `gte`, `exists`, `contains`, `len_gt` and `len_lt`. `lt` and the others order ids by number (`FT-9` before `FT-564`) and closed lists by their rank (priority `none` < `low` < `normal` < `high` < `urgent`). `contains` is a substring in any case on text, and an element in any case on a list such as `tags`. `len_gt` and `len_lt` take a whole number and compare the length of a text (in characters) or of a list (`{"subject":{"len_gt":80}}`). A list value on a list field means it holds all of them (`{"tags":["a","b"]}`); the key `tag` is taken as `tags`. A value of the wrong type (`"blocked":"yes"`, priority `3`) is refused with the type it needs, and so is an empty object (`{"status":{}}`), except on a link key (below). `updated` and `created` take a date in the home zone (`2026-12-01`, a bare date means the whole day, also with `eq` and `ne`), a time as rows show it (`2026-12-01T09:30:00.000-07:00`) or milliseconds since 1970; date fields (`due`, `start`, `planned`) take the same forms and compare as instants whatever offset they were written with, and an impossible date such as `2026-13-45` is refused. An offset is `Z` or a sign, one or two digits of hours and, after a colon, two of minutes (`-07:00`, `+05:30`, `-7`); any other form, such as `--5:00`, is refused. Links have their own keys: `link` for links out of the item and `linked_from` for links into it, each an id (`{"link":"FT-5"}`), an object with `type` and `to` (`from` for `linked_from`), either one alone (`{"linked_from":{"type":"blocks"}}`), or `{"exists":false}` for none. `relates` has no direction: `link` and `linked_from` both match it from either end. A link to an item a plain find hides (an unconfirmed import, or a mark when `kinds` does not name it) does not count, so a link filter never shows that such an item exists. `pr` takes a pull request number (`572`, `"#572"` or `"gh:owner/repo#572"`) and finds the items that link to it. Also usable: `kind`, `id` (alone, it also counts the ids of kinds a plain find leaves out in `other_kinds`, as a text search does), `parent`, `closed`, `claimed`, `blocked`, `has_children` and the computed fields. A sensitive field cannot be filtered on. `touched` finds what one actor did in a time window, for an end-of-day check of your own tickets: `"me"` (you, since the start of today in the home zone) or `{"by":"me","since":"today","until":"2026-12-15"}`. `by` is `me` (every chat of your agent), `session` (this chat only: the session you send), an agent name, or a session id such as `s-12-ab3d`; `since` and `until` take `today`, `yesterday`, a home-zone date or time, or milliseconds. It keeps the items that actor created, updated, moved, closed, reopened, voided, commented on, linked, unlinked, attached a file to or took one off, and each row gets `touched`, the list of what was done (`["commented","updated"]`). When `touched` finds nothing, the result says why in `touched_note`: no change by that name is recorded at all (a typo), or a bare name looks only at today. Who wrote an item: `created_by` and `updated_by` are the agent of its first and last change (`{"created_by":"flynn"}`), and `prov` is the provenance label `get` shows; all three also work in `fields`.
  - `fields`: up to 20 field names to put in each row (`updated` and `created` show the time in the home zone, such as `2026-12-01T09:30:00.000-07:00`, which a filter takes back unchanged). Without it, the kind's main fields are used. A name the rows cannot have is ignored, and the query's `warnings` says so and names the closest real field. `resolution` gives how a closed item ended (`done`, `wont_do`, ...) and is left out when there is none (an open item, or one closed without one); the closing note itself is a comment, read it with [history](../mcp-tool/history.md).
  - `order`: `id` (the default), `-id`, `updated`, `-updated`, `created`, `-created`, `urgency` or `-urgency`.
  - `limit`: 1 to 200, default 25.
  - `cursor`: the `next_cursor` of an earlier answer, with all other arguments unchanged. It resumes after the last row sent. In `id` and `created` order, writes between pages neither repeat nor skip rows; in `updated` and `urgency` order, a row that changes between pages can be skipped or sent again.
  - `count_only`: true returns only the counts.
  - `seen`: true adds `unseen` and your `seen` marker to each row (needs an identity). A row you have never seen has no `seen` key. To list only what changed since you looked, filter `{"unseen":true}`: items you have never seen, or that someone else changed after your marker (`apply` op `mark_seen` moves it).
  - `label`: up to 80 characters, repeated in the result so you can tell the queries apart.
  - `view`: `logs` reads the log feed instead of items. It takes `filter` keys `source`, `level`, `since`, `unacked` and `text`, plus `limit` and `count_only`. Each line carries a short `message`. A query of a batch that failed is logged with its message and no value.
- `max_bytes`: 500 to 200000, default 24000, shared by all queries.
- `cost_hint`: true adds `cost`, the size of the answer and two cheaper ways to ask (`fields` names the field that names those rows, such as `subject` for tickets).
- `session`: your session handle, see [brief](../mcp-tool/brief.md).

## What comes back

`results`, one entry per query in order, and `queries` (their number). A query entry has `counts` (`total` and `by_kind`), `state`, `rows`, `shown` and `query` (its index). A row is flat: `id`, `kind`, `v` and each field as its own key. Send `v` back as `expected_version`. A claimed item shows `held_by`. When a `filter` naming ids (and no `state`) leaves closed ones out, the entry has `closed_left_out` with their `count` and up to 20 `ids`. When items that would match are hidden until the filter names a field (unconfirmed asset imports), the entry has `hidden` with their `count` and the `show` filter that lists them.

If a query is cut by the byte budget, it has `truncated`, a `narrow` hint and `next_cursor`. A query whose first row does not fit still sends its `counts`. A query the budget could not fit at all is listed in `skipped_queries`. A log row shows `touched` when it differs from `seq` (a repeated or acknowledged line); `filter.since` follows `touched`. A log query returns `entries`, `cursor`, `more`, `floor` and, when it can continue, `next_since`: send it as `filter.since` for the next page.

## When it fails

A bad query fails alone. Its entry holds `error` with `code` and `argument_errors`, and the other queries still answer. `failed` counts them.

- `invalid_argument`: a bad `touched` (an unknown key, a bad date, or `me` on a connection with no agent name), an unknown kind or filter key (the message names the closest key, or lists the real keys when none is close; a link type such as `blocks` points at the `link` key), a bad link filter or link type, a bad operator, a value of the wrong type for its field, or a bad `updated` or `created` date. Fix the named argument.
- `not_permitted`: you filtered on a sensitive field. Filter on another field.
- `cursor_invalid`: the cursor is from a different query. Send `next_cursor` unchanged, with the same other arguments.
- `invalid_argument` on `/max_bytes`: too small for that many queries. The message gives the minimum.
- Log queries refuse `kinds`, `state`, `fields`, `order` and `cursor`.

## Example

```
find {"queries": [{"text": "login", "kinds": ["bug"], "limit": 10}, {"filter": {"updated": {"gte": "2026-12-01"}}, "order": "-updated", "count_only": true}]}
```

What you touched today, closed ones included:

```
find {"queries": [{"filter": {"touched": "me"}, "order": "-updated"}]}
```

## See also

- [get](../mcp-tool/get.md): read what you found
- [history](../mcp-tool/history.md): what changed
- [logs](../registry/logs.md): the log summary that goes with `view: logs`
