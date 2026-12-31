---
id: claim
kind: mcp-tool
summary: Claim items (a lease) or renew one
spec_hash: e77879da3d654f28
---

# claim

Writes: yes

Takes a lease on items so nobody else changes them until it ends. Use it before long work on an item. Comments are never blocked by a lease.

## What it needs

Send exactly one of `ids` or `renew`.

- `ids`: 1 to 50 item ids to claim. They must exist, be open and be free.
- `renew`: `{"id":"cl-3","token":"..."}`, a lease you hold, to extend.
- `ttl_s`: lease length in seconds, 1 to 3600, default 900. A renew counts from now.
- `note`: up to 200 characters, kept with the lease.
- `paths` (up to 20, each an exact file path, or a folder and all under it) and `devices` (up to 10): what you will touch. Not built yet: a call that sends either is refused as `not_supported` and nothing is claimed.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `claim` is gated by the freshness gate.

## What comes back

For a new lease: `claim` (like `cl-3`), `token`, `generations` (one number per item), `ttl_s` and `expires_in_s`, plus `ledger` and `receipt` as in [apply](../mcp-tool/apply.md). In `mws.items`, `version` is each item's own `v`, the one to send as `expected_version`, and `generation` is the claim generation: never send a generation as a version. Keep the token: you need it to write, renew and release. The same call with the same key returns the same token while the lease is live and the server has not restarted. A lost token cannot release: wait for the lease to end, or ask the owner.

For a renew: `claim` and the new `expires_in_s`.

To change a claimed item, give the claim to `plan` (or to an inline `update` in `apply`), then pass `release_after` to `apply` to let go.

## When it fails

Nothing is written. Each problem names its item.

- `locked`: someone else holds it. The problem carries `holder`, `session`, `claim`, `expires_ms`, `t_local` and `seconds_left`. Wait, or comment meanwhile. If the lock is your own (same session), the problem says `yours: true` and `legal_next` says to send the same call with your `claim`.
- `not_found`: the item does not exist or was undone.
- `illegal_state`: the item is closed.
- `claim_not_found`: no such claim. `get` the item with `view: work` to see its live claim.
- `not_permitted`: the token does not match.
- `claim_expired`: the lease was released. Claim again.
- `stale_generation`: someone claimed an item again since. Claim it again.
- `not_supported`: you sent `paths` or `devices`, which are not built yet.
- `invalid_argument`: both or neither of `ids` and `renew`, more than 50 ids, or a bad `ttl_s`.
- `orient_required`: only in `enforce` mode, call `brief` and retry.

## Example

```
claim {"ids": ["FT-12"], "ttl_s": 600, "idempotency_key":"k-<new key>"}
claim {"renew": {"id": "cl-3", "token": "..."}, "idempotency_key":"k-<new key>"}
```

## See also

- [release](../mcp-tool/release.md): give the lease back
- [plan](../mcp-tool/plan.md): pass the claim with your changes
- [get](../mcp-tool/get.md): `view: work` shows who holds an item
