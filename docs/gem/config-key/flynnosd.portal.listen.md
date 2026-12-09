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
- `GET /events`: the change stream (server-sent events). Needs a session; one session may hold 4 streams at once (a fifth is refused with 429) and the whole listener 32. A stream ends when its session is signed out, revoked, idle or past its age limit; it asks once a minute without renewing the session, so a stream left open never keeps a session alive.

Why: the Portal always requires sign-in, on the home network too, so the daemon's own door stays on loopback and Caddy is the one door out.
