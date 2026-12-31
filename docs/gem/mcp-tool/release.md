---
id: release
kind: mcp-tool
summary: Release claims (one or many, all or nothing)
spec_hash: de8ee82ee3cc0636
---

# release

Writes: yes

Gives a lease back, one claim or up to 50 at once, so others can change the items without waiting for it to end.

## What it needs

Send `claim`, or `claims`, not both.

- `claim`: one claim id, like `cl-3`.
- `token`: its token. Over MCP each claim needs its token.
- `claims`: 1 to 50 objects `{"claim":"cl-3","token":"..."}`. All or nothing: one bad or repeated claim refuses the whole batch and names each problem.
- `disposition` (required, FT-1129; Bosun, so no work is dropped): how you leave the work, one of `done`, `waiting`, `blocked`, `yielded`. A release without it is refused, and the refusal names the four values and shows an example call. The schema lists the same values the server checks (FT-1205). It is written in front of the reason (`[waiting] ...`) in the history, and the brief shows your own recent releases under `you` as `type: released` rows with `disposition` and `reason`.
- `reason`: 1 to 500 characters, kept on the ledger with the release and shown with it in each item's [history](../mcp-tool/history.md). With a `disposition` at most 480.
`waiting` needs a wake note in the `reason`: `WAKE: <condition> -> <next step>`. `blocked` and `yielded` need a `reason` that says what is left and what comes next. The tool's schema lists the four values.
- `wake`: a typed wait, `{on, ref, then, by}`. Not built yet: a release that sends it is refused as `not_supported` and the lease is kept. Write `WAKE:` in `reason`.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `release` is never gated.

## What comes back

The write result and `receipt` as in [apply](../mcp-tool/apply.md). A batch also lists the claims under `released`. Each item's history shows the release with its reason as `reasons`, and `by` names the agent that held the claim. A claim the owner ends from the Portal is not shown as a release row.

## When it fails

Nothing is written.

- `claim_not_found`: no such claim.
- `not_supported`: you sent `wake`, which is not built yet.
- `not_permitted`: the token is missing or wrong (a problem at `/token`, or at `/claims/<i>` in a batch). If the claim is yours, `legal_next` says how to fix it: send the token again, get a lost token back by sending your claim call again with its key, or let the lease run out. Only the owner can release without it.
- `illegal_state`: it is already released.
- `invalid_argument`: no `disposition` (`legal_next` lists done, waiting, blocked and yielded), neither `claim` nor `claims`, both, a claim id that does not look like `cl-3`, a `disposition` that is not one of the four, or a `waiting`, `blocked` or `yielded` release without the reason it needs (`waiting` without `WAKE:`).
- `idempotency_key_reused`: the key belongs to another request.

## Example

```
release {"claim": "cl-3", "token": "...", "disposition": "done", "reason": "merged in PR 7", "idempotency_key":"k-<new key>"}
release {"claim": "cl-4", "token": "...", "disposition": "waiting", "reason": "WAKE: PR 8 CI green -> merge it and close the ticket", "idempotency_key":"k-<new key>"}
release {"claims": [{"claim": "cl-3", "token": "..."}, {"claim": "cl-4", "token": "..."}], "disposition": "done", "idempotency_key":"k-<new key>"}
```

## See also

- [claim](../mcp-tool/claim.md): take a lease
- [apply](../mcp-tool/apply.md): `release_after` releases once the write is done
