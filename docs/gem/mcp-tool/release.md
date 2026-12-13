---
id: release
kind: mcp-tool
summary: Release claims (one or many, all or nothing)
spec_hash: 41cd89c373c50760
---

# release

Writes: yes

Gives a lease back, one claim or up to 50 at once, so others can change the items without waiting for it to end.

## What it needs

Send `claim`, or `claims`, not both.

- `claim`: one claim id, like `cl-3`.
- `token`: its token. Over MCP each claim needs its token.
- `claims`: 1 to 50 objects `{"claim":"cl-3","token":"..."}`. All or nothing: one bad or repeated claim refuses the whole batch and names each problem.
- `reason`: 1 to 500 characters, kept in history with the release.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `release` is never gated.

## What comes back

The write result and `receipt` as in [apply](../mcp-tool/apply.md). A batch also lists the claims under `released`. The reason shows in each item's history as `reasons`.

## When it fails

Nothing is written.

- `claim_not_found`: no such claim.
- `not_permitted`: the token is missing or wrong. Only the owner can release without it.
- `illegal_state`: it is already released.
- `invalid_argument`: neither `claim` nor `claims`, both, or a claim id that does not look like `cl-3`.
- `idempotency_key_reused`: the key belongs to another request.

## Example

```
release {"claim": "cl-3", "token": "...", "reason": "done", "idempotency_key": "k-9d8c7b6a"}
release {"claims": [{"claim": "cl-3", "token": "..."}, {"claim": "cl-4", "token": "..."}], "idempotency_key": "k-9d8c7b6c"}
```

## See also

- [claim](../mcp-tool/claim.md): take a lease
- [apply](../mcp-tool/apply.md): `release_after` releases once the write is done
