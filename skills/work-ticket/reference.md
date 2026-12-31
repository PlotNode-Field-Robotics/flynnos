# Work a ticket: reference

Rests on: RL-15, RL-25, RL-51, RL-72, RL-88, RL-93, RL-94, RL-97, F-062.3, CLAUDE.md (PR flow).

## Calls

- Read: `get {"ids":["FT-123"],"view":"work","session":"<session>"}`.
- Claim: `claim {"ids":["FT-123"],"ttl_s":900,"idempotency_key":"k-1a2b3c4d","session":"<session>"}`; renew with `{"renew":{"id":"cl-3","token":"<token>"},"idempotency_key":"..."}`.
- Update: `apply {"ops":[{"op":"update","id":"FT-123","expected_version":"v:2","set":{"status":"doing"}}],"idempotency_key":"k-..."}`; take `expected_version` from your last read.
- Comment: `comment {"id":"FT-123","body":"PR 7 opened; CI running."}`. Comments are never locked.
- Close: a `close` op with a resolution, and a comment naming the PR. A claimed item's writes must present the claim.
- Release: `release {"claim":"cl-3","token":"<token>","disposition":"done","reason":"merged in PR 7","idempotency_key":"k-..."}`.

The tokens above are placeholders. A real token never goes in a file, comment, commit or log.

## Evidence a ticket is done

All of these, in the ticket (the same list `review` checks and a later merge tool is meant to check, F-062.3):

- the PR is linked to the ticket;
- CI (`ci`) is green on the merged commit;
- it was reviewed as RL-94 says;
- the ticket is closed and its closing comment names the PR (RL-88);
- every done-line of the work order is answered in `return_work`;
- every follow-up is a ticket, not a sentence in a chat (RL-93); audit or review findings are grouped as RL-97 says (see `capture`).

## New tickets you create

Give each: a category, at least two tags, a priority, a parent epic, and a body that says why (RL-25).

## Commit and PR hygiene

- Author and committer identity, UTC dates and the attribution lines: as CLAUDE.md rule 1 says. Do not type a real name into a file, message or PR.
- No private data, addresses, serials, keys or tokens in any file, message, issue or PR (RL-49, RL-51). Tests use synthetic data (`AS-1`, `Pump A`, `example.test`).
- Free GitHub Actions only (CLAUDE.md rule 3). Pin any action by full commit sha.
