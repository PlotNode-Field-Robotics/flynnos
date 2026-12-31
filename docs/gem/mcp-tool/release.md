---
id: release
kind: mcp-tool
summary: Release claims (one or many, all or nothing)
spec_hash: 61332407c136e268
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
`waiting` needs a `wake`, or a wake note in the `reason`: `WAKE: <condition> -> <next step>`. `blocked` and `yielded` need a `reason` that says what is left and what comes next. The tool's schema lists the four values.
- `wake`: a typed wait, `{on, ref, then, by}`. See below.
- `idempotency_key` (required): 8 to 128 characters, see [apply](../mcp-tool/apply.md).
- `session`: your session handle, see [brief](../mcp-tool/brief.md). `release` is never gated. A session with no model on record gets `model_warning` once, see [brief](../mcp-tool/brief.md).

## A typed wait

`wake` says what the work waits for in a way FlynnOS can check. `ref` is what is waited for and `then` is the next step, each 1 to 200 characters. `by` is a date like `2026-12-08`.

| `on` | `ref` | Met when |
| --- | --- | --- |
| `flynn` | the question, like `FT-9` | the question is closed |
| `item` | a ticket | it is closed |
| `ci` | a pull request like `#12`, or a branch | the pull request is merged; a branch with a job running is waiting |
| `review`, `merge` | a pull request | it is merged (no review is read) |
| `live` | a pull request | the installed build holds it |
| `job` | a device job, like `J-4` | its record says it ended |
| `returned` | a work order, like `CP-3` | it is returned, closed or expired |
| `time` | a date | that day has come |
| `other` | free text | the `by` date has come; `by` is required |

When FlynnOS cannot tell, the wait is unknown, which is never shown as red. GitHub is read from the watcher's saved state, so a finished CI run on a branch or an open pull request reads as unknown.

The wait is kept on the release's record. The reason also gets the line `WAKE: ...`, after what you wrote, so older readers see it; a long reason cuts that line short. The newest statement wins: a later claim ends the wait, and a later write of the ticket's `status` or `waiting_on`, or a later question, replaces it. A wait on Flynn is met once he has answered. An old `WAKE:` line reads as `other` with no date.

## What comes back

The write result and `receipt` as in [apply](../mcp-tool/apply.md). A batch also lists the claims under `released`. Each item's history shows the release with its reason as `reasons`, and `by` names the agent that held the claim. A claim the owner ends from the Portal is not shown as a release row.

## When it fails

Nothing is written.

- `claim_not_found`: no such claim.
- `not_permitted`: the token is missing or wrong (a problem at `/token`, or at `/claims/<i>` in a batch). If the claim is yours, `legal_next` says how to fix it: send the token again, get a lost token back by sending your claim call again with its key, or let the lease run out. Only the owner can release without it.
- `illegal_state`: it is already released.
- `invalid_argument`: no `disposition` (`legal_next` lists done, waiting, blocked and yielded), neither `claim` nor `claims`, both, a claim id that does not look like `cl-3`, a `disposition` that is not one of the four, a `waiting`, `blocked` or `yielded` release without the reason it needs (`waiting` without `wake` or `WAKE:`), or a `wake` that is not right: an unknown `on`, a missing `ref` or `then`, a `by` that is not a date, `time` whose `ref` is not a date, or `other` without `by`.
- `idempotency_key_reused`: the key belongs to another request.

## Example

```
release {"claim": "cl-3", "token": "...", "disposition": "done", "reason": "merged in PR 7", "idempotency_key":"k-<new key>"}
release {"claim": "cl-4", "token": "...", "disposition": "waiting", "reason": "WAKE: PR 8 CI green -> merge it and close the ticket", "idempotency_key":"k-<new key>"}
release {"claim": "cl-5", "token": "...", "disposition": "waiting", "wake": {"on": "merge", "ref": "#8", "then": "check it live"}, "idempotency_key":"k-<new key>"}
release {"claims": [{"claim": "cl-3", "token": "..."}, {"claim": "cl-4", "token": "..."}], "disposition": "done", "idempotency_key":"k-<new key>"}
```

## See also

- [claim](../mcp-tool/claim.md): take a lease
- [apply](../mcp-tool/apply.md): `release_after` releases once the write is done
