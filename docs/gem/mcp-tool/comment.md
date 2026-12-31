---
id: comment
kind: mcp-tool
summary: Add comments (append-only, one or many)
spec_hash: 0f3f2210539e6b54
---

# comment

Writes: yes

Adds a note to an item, or up to 50 notes to many items in one call. A comment edits nothing, is never locked by a claim and cannot conflict with another writer.

## What it needs

Send `id` with `body`, or `comments`, not both.

- `id`: the item.
- `body`: 1 to 4000 characters, not blank.
- `comments`: 1 to 50 objects `{"id":"FT-12","body":"..."}`. All or nothing: one bad id or body refuses all and names each problem. An item may appear more than once.
- `reverses` (optional): the comment (`cm-7`) or receipt (`rc-7`) this note takes back, kept on the write's receipt. One call names one target. See [comment](../plan-op/comment.md).
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `comment` is gated by the freshness gate. A session with no model on record gets `model_warning` once, see [brief](../mcp-tool/brief.md).

## What comes back

The write result and `receipt` as in [apply](../mcp-tool/apply.md). One comment returns its `object` (`cm-N`) and the item to read back. A batch returns `comments`, the list of `cm-N` ids, and `comment_items`, each id paired with its item (`{"comment":"cm-3","item":"FT-12"}`). The same body twice on one item in a batch still goes in, with a `duplicate_comment` warning.

## When it fails

Nothing is written.

- `not_found`: an item does not exist, or there is no such comment or receipt to reverse. In a batch, the problem path says which one (`/comments/1/id`).
- `invalid_argument`: `body` is blank or too long, `id` is not an id, both forms were sent, `id` or `body` is missing, or `reverses` is not `cm-n` or `rc-n`.
- `idempotency_key_reused`: the key belongs to another request.
- `orient_required`: only in `enforce` mode, call `brief` and retry.

## Example

```
comment {"id": "FT-12", "body": "Blocked on the schema; see FT-1.", "idempotency_key":"k-<new key>"}
comment {"comments": [{"id": "FT-12", "body": "Blocked on the schema."}, {"id": "FT-13", "body": "Done in PR 7."}], "idempotency_key":"k-<new key>"}
```

## See also

- [comment](../plan-op/comment.md): the same write as an op in `apply`
- [claim](../mcp-tool/claim.md): a claimed item can still be commented
- [get](../mcp-tool/get.md): `view: work` shows the last comment
