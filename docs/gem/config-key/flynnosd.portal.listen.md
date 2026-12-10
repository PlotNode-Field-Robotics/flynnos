---
id: flynnosd.portal.listen
kind: config-key
summary: flynnosd config key `portal.listen`
spec_hash: a32ca89c408c3d75
---

# flynnosd.portal.listen

`[portal] listen` turns on the Portal's API listener and says where it listens: a loopback address like `127.0.0.1:8791`. With no `[portal]` section, nothing listens. A non-loopback address is refused when the config is read, so the listener can never be reached from the network without the reverse proxy (Caddy) in front.

```toml
[portal]
listen = "127.0.0.1:8791"
```

Every `/api/v1` route except `health`, `build` and the four open sign-in routes, and the `/events` stream, answers 401 unless the request carries a valid Portal session cookie (`__Host-session`). An agent bearer token is never a way in here: it is refused on every Portal route, even next to a good cookie. With no sign-in host named in `[portal] hosts` nobody can sign in, so everything stays 401.

**Route groups** (all JSON; the sign-in ones are described under `portal.hosts`):

- `GET /api/v1/health`, `GET /api/v1/build`: open. Up, and which web build is in place.
- `/api/v1/auth/...`: sign in, enrol, re-check, add and revoke passkeys, sign out, and the lists on the security page.
- `POST /api/v1/command`: a plan or apply envelope from the signed-in session. The write is recorded as `flynn`, role human on the web channel (never the owner, never an MCP agent), whatever the request says; an unknown field in the envelope is refused, and no header can name another writer. Because the person is signed in with a passkey, the ledger gives the write the person's own provenance (the top label, a suggestion for Flynn to confirm), not an agent's. The same checks as `plan` over MCP run first: a `<sensitive>` placeholder or read mask is refused as a value, and a proposed procedure's `SKILL.md` and files are read and checked (front matter, no hidden characters); a refusal is a 422 with `problems`, and nothing is written.
- `GET /api/v1/index`: the compact item index the page keeps in the browser so search works with no round trip and offline. Per item: `id`, `kind`, `title`, `status`, `tags`, `updated`, `v`, and nothing else; a field a kind marks sensitive is never sent. It comes in pages (`limit` 1 to 1000, default 500, and the page is cut short at 256 KB; follow `next` with `after`). The first full listing gives a `head`; later ask `since=<head>` to get only what changed (items voided meanwhile come as `{"id","gone":true}`). Every answer names its `epoch`; keep it with `head` and send both (`since=<head>&epoch=<epoch>`). The epoch changes when the daemon restarts (a restore needs one) and when the model changes what a row holds (a field marked sensitive, say). A `since` with no epoch, another epoch, or ahead of the server answers `reset: true` with a full listing, and the page drops its copy once, on the first page that says `reset`; the walk then goes on with only `after` (no `since`, no `epoch`). People records (kind `person`) are left out of the index entirely: that is the safe default for the strictest privacy class (RL-53) until Flynn decides otherwise. The answer carries an `ETag` (it holds the epoch, so a model change never answers 304); send it back as `If-None-Match` for a 304 with no body. It is gzip when the page accepts it.
- `POST /api/v1/capture`: one thought in, with no kind (Claude files it later). Body `{"subject", "idempotency_key"}` plus optional `body` and `tags`; any other field is refused. Same session, same page rules and same `capture` op as MCP `apply`; recorded as `flynn`. The key is required and is what makes the offline queue safe: sending the same capture again (any later day) answers 200 with `replayed: true` and writes nothing; the same key with different text answers 409 `idempotency_key_reused`. A write that carries a stale `expected_version` answers 409 `conflict` with the current version and who changed it, and the page shows it as a conflict instead of retrying.
- `GET /events`: the change stream (server-sent events). Needs a session; one session may hold 4 streams at once (a fifth is refused with 429) and the whole listener 32. A stream ends when its session is signed out, revoked, idle or past its age limit; it asks once a minute without renewing the session, so a stream left open never keeps a session alive.

Why: the Portal always requires sign-in, on the home network too, so the daemon's own door stays on loopback and Caddy is the one door out.
