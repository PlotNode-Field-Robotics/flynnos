---
id: get
kind: mcp-tool
summary: Get items by id (several at once)
spec_hash: 1e35f60038432e4a
text_unchanged: the page already named subject; only the description example changed
---

# get

Writes: nothing, it only reads

Reads up to 50 items or lookup lists by id in one call. Items are ids like `FT-12`. Lookup lists start with `@`, like `@kinds`; `@gem` is the list of manual pages.

## What it needs

- `ids` (required): 1 to 50 item ids or `@` names. Each `@` name has its own page under [registry](../registry/kinds.md). Several `@view` ids per call are limited to three; the others answer `busy`, ask again.
- `view`: `summary` (the default: the kind's main `fields` and `tags`, `state`, `parent`, `held_by`), `work` (the same fields, plus `priority`, `category`, `due`, `waiting_on`, `why` and `body` when set (a body over 1,500 characters is cut, with `body_more`), an article's first 10 `claims` with `claims_count` by mark and `claims_more`, and `links`, `linked_from`, `blocked_by`, `children`, `claim`, `attachments`, the fields of its own ticket kind (`severity`, `repro`, `goal`, `acceptance` and so on; those not set are named in `empty_fields`), `comments` with the count and the last one (`comment` its `cm-` id, `agent`, `t`, `body`; with more than one, `read_all` is the `history` call that reads them all), and computed fields; at most 20 `children`, open first, with `children_total` and `children_more`, the find that lists them all), `full` (work with every field, and who created and last changed it) or `history` (the last 20 rows of changes; older entries are counted in `history_omitted`. Three or more links or unlinks in a row by one writer are one row with its `count`, `oldest_seq`, the first 10 `links` by name and `links_omitted`; `history_more` reads each entry). The work and full views leave out what is empty, said once here: a null `claim` or `parent`, empty `links`, `linked_from`, `blocked_by`, `children`, `attachments`, `comments` when there are none, and computed values that are false or 0 (`ready`, `overdue`, `due_soon`, `urgency`); a missing key means nothing is there. A file is listed once, in `attachments`, with its older versions and prunable links on its row. In a summary, a status update, note or article gives its `body` when short and `body_chars` with `body_more` (the call that reads it) when long; a category is its `code` and `label`, a device its `name`, `job` and `system`.
- `fields`: up to 20 field names to keep. Computed names such as `urgency` or `blocked` come back under `computed` in every view. A name the item's kind does not have is ignored and a `warnings` line says so and names the closest real field. On a lookup list it picks top-level keys.
- `seen`: true adds your seen marker and what changed since to each item. It needs an identity on the connection.
- `show`: true with exactly one item id also puts that item's page on Flynn's open Portal screen. The answer adds `show` with `sent` true or false. A false is not an error: it carries a `note` saying why nothing was sent.
- `max_bytes`: 500 to 200000, default 24000. The answer is cut at this size: an item that does not fit has its longest texts and lists cut short, and its `cut` says what was shown of how much. In `view: history` long texts in the entries are shortened first (each entry's `cut` says which), then the oldest entries are left out (counted in `history_omitted`); `history_more` is the call that reads them.
- `cost_hint`: true adds `cost`, what this read cost and what a cheaper one would cost.
- `session`: your session handle, see [brief](../mcp-tool/brief.md).

## What comes back

`view`, `items` and, when needed, `not_found` (ids that never existed), `voided` (ids that were voided, each with its `receipt`, `t_local`, `agent`, `reasons` and `duplicate_of` when a link names one), `invalid_ids` (ids not understood, each with a message), `warnings`, `truncated` with `omitted_ids`, `partial_ids` (items cut to fit) and a `narrow` hint. Each item has `id`, `kind`, `v`, `fields` and `prov`, who wrote its text. Send `v` back as `expected_version` when you write. `url` is the item's permanent Portal address, only when the owner set a Portal origin; in the work and full views it comes once as `url_pattern` (with `{id}` in it) and not on each item. Link records (`LK-n`) never change either end's version. `relates` is stored once, with the lower id first, so read it from either side.

A lookup list comes as an item with `kind: "registry"` and its data under `fields`.

`@sessions` (also `@sessions/live`) lists the live sessions (with `model_claimed` when a session named its model) and counts the others as `not_live`; `@sessions/all` lists every session the server has seen. A row leaves out a `cursor` or `focus` that holds nothing.

## When it fails

- `invalid_argument`: no id understood at all (one bad id among good ones is listed under `invalid_ids` instead; spaces and a lower-case prefix are fine), `ids` empty or over 50, an argument the tool does not know, or `show` with a list or an `@` name. The message names the argument.
- `not_found`: none of the ids exist. The error lists them. When they were voided the message says so, `voided` gives the details and `legal_next` points at `history` for the id. Look one up with [find](../mcp-tool/find.md). If only some are missing, the call works and `not_found` lists those.
- `not_permitted` with `needs_scope`: `@devices`, `@device/...`, `@health` and `@kora` need the `devices:read` scope on top of read. Only the owner can add it.
- An answer over `max_bytes` is not a failure. `truncated`, `omitted_ids` and `partial_ids` say what to ask for again alone.

## Example

```
get {"ids": ["FT-12", "@kinds"], "view": "work"}
get {"ids": ["FT-12"], "view": "full", "fields": ["subject", "status"]}
```

## See also

- [find](../mcp-tool/find.md): search for the ids
- [history](../mcp-tool/history.md): who changed what
- [kinds](../registry/kinds.md): the lookup lists
- [apply](../mcp-tool/apply.md): write what you read
