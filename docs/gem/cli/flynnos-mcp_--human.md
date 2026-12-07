---
id: flynnos-mcp --human
kind: cli
summary: flynnos-mcp flag --human flynn
spec_hash: 91a9c95d5a5f2303
---

# flynnos-mcp --human

Says "this connection is Flynn himself, using a trusted app", so what it writes is marked as a person's work and not an agent's.

```
restrict,command="flynnos-mcp --data /var/lib/flynnos/disc.seg --human flynn --session mac-app --read-only false" ssh-ed25519 AAAA... portal
```

What you get:

- Every write is stamped with the name `flynn` and the role `human`. In the ledger and in `history` it is told apart from every agent. The Mac app shows it as "Flynn (via Mac app)".
- Create, edit, close, comment, capture, lanes and bulk work with no Touch ID.
- It is not the owner. Owner-only powers (answering a question, closing someone else's unanswered question, releasing someone else's claim) are refused exactly as for an agent. They still need an owner proof (Touch ID), which never travels over MCP.

Why it is safe:

- Only the command line sets it. An agent reaching ARCADE over an ssh key has its own forced command with `--agent NAME`, so it cannot add `--human`.
- The name `flynn` is reserved: `--agent flynn`, an HTTP `x-flynnos-agent: flynn` header, a hub hello with that agent name and a remote client named `flynn` are all refused.
- `--human` takes only the value `flynn`, cannot be combined with `--agent`, `--http` or `--hub`, and the `FLYNNOS_AGENT` environment variable cannot make a human.
- Behind the flag, a human is gated exactly like an agent (TRON role `human` counts as `agent` for ops and rules, never as `owner`).

Limit: the shared ledger service trusts its local socket (same user, mode 0600) to say who a client is, as it does for agent names. Anyone who can already run code as the service user can say "human" (a local agent that starts `flynnos-mcp` from its own MCP config can pass `--human flynn`), and could then undo Flynn's human writes, but can never become the owner.
