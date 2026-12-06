# Remote MCP with OAuth: threat model and design (v1)

Status: **design for review, no code yet.** Builds design A from the research in
`docs/research/remote-mcp/oauth-free.md` (PR #151, FT-13). The owner approved
building design A on the host `mcp.plotnode.io`; the decision entry is still to
be written. The Cloudflare side (DNS, tunnel, rules) is the owner's; this work
only builds and tests code on localhost. Nothing here exposes anything to the
internet.

Inputs: F-007 (agent identity is self-asserted until per-agent auth), F-015 §6
(owner proof is a signature from an owner key, never self-asserted) and §8
(audit under everything), F-023 (few tools, token budget), F-029 (FlynnOS on
ARCADE, reached over SSH for now). Specs: MCP authorization 2026-07-28, RFC 9728
(protected resource metadata), RFC 8414 (AS metadata), RFC 7636 (PKCE), RFC 8707
(resource indicators), RFC 7009 (revocation), RFC 9207 (`iss` in the
authorization response), OAuth 2.1 and the OAuth security BCP (RFC 9700),
Client ID Metadata Documents (CIMD).

Words: **RS** = the resource server (`/mcp`). **AS** = the authorization server
(`/authorize`, `/token`, `/revoke`). Both are one process on one hostname.
**Grant** = one owner approval; it owns one live refresh token and its access
tokens. **Owner** = the human with USER RIGHTS (F-015 §1).

---

## 1. Goal and non-goals

Goal: Claude on the web, the phone and Cowork reaches FlynnOS on ARCADE through
`https://mcp.plotnode.io/mcp`, as a named agent, read-only or read-write, with
tokens the owner granted and can revoke at once.

Non-goals (this design):
- Owner level over MCP. A remote token is always an **Agent** principal. No
  remote path stamps owner level or USER RIGHTS (F-015 §6 stays true).
- A LAN listener. F-007's stage-2 rule still applies to any LAN bind.
- Changing stdio. `flynnos-mcp` over stdio (and over SSH, F-029) is unchanged.
- App Safety (runtime safety of the robot); that is `docs/app-safety/`, later.

## 2. Shape

```
Claude (Anthropic cloud) ──HTTPS──▶ Cloudflare edge ──tunnel──▶ cloudflared (ARCADE)
                                    (2nd layer only)                 │ http://127.0.0.1:PORT
                                                                     ▼
                         flynnos-mcp --http 127.0.0.1:PORT --public-url https://mcp.plotnode.io
                         ┌───────────────────────────────────────────────────────────┐
                         │ /.well-known/oauth-protected-resource[/mcp]   (RFC 9728)   │
                         │ /.well-known/oauth-authorization-server       (RFC 8414)   │
                         │ /authorize  /authorize/confirm  /token  /revoke            │
                         │ /mcp  ← bearer check → grant → {agent, read_only, scopes}  │
                         └──────────────┬──────────────────────────┬──────────────────┘
                                        │ hub socket (same uid)     │ grant store (file lock)
                                        ▼                           ▼
                              GRID (flynnosd): TRON, ledger     <data dir>/auth/grants.json
                                        ▲                           ▲
                                        └── flynnosd grants list | pending | approve | revoke
```

- **One new mode, switched on by `--public-url`.** Without it, `--http` behaves
  exactly as today. With it: OAuth is required on `/mcp`; the static
  `--http-token-env` bearer is refused at startup; the `x-flynnos-agent`,
  `x-flynnos-session` headers no longer set identity (they are ignored and the
  mismatch is audited); `--agent` and `--read-only` are refused (identity comes
  only from the token).
- **Loopback bind only in this mode.** The server refuses a non-loopback address
  with `--public-url`. TLS is the tunnel's job; the server never speaks plain
  HTTP to the internet.
- **The HTTP front end does not own the ledger.** It is a hub client (the
  existing Unix-socket protocol in `hub.rs`): each MCP session opens a hub
  connection whose hello carries the agent, session and `read_only` taken from
  the grant, never from the request. GRID stays the one writer. The hub trusts
  same-uid peers, which this process is.
- **The host check stays on:** allowed host `mcp.plotnode.io` (DNS-rebinding
  guard as today); `Origin` is checked on the browser POSTs (§5).

## 3. Threat model

Assets: the ledger (items, history, claims), the ability to write as an agent,
the owner's attention (approvals), and the grant store.

Who can reach what:

| Actor | Reaches | Can do without a grant | Must never get |
|---|---|---|---|
| Anyone on the internet | metadata, `/authorize`, `/token`, `/revoke`, `/mcp` (via the tunnel) | read public metadata; start a pending request (rate limited); get 401s | a code, a token, any ledger data |
| Any other Claude user | the same, through Anthropic's cloud, with Claude's real `client_id` | start the flow and reach the consent page | a grant (needs the owner's one-time code) |
| Claude acting for the owner | the same | — | more than the grant gives; another grant's session |
| A holder of a leaked access token | `/mcp` until expiry or revocation | what the grant allows, for at most 1 h | a refresh, other grants, owner level |
| A holder of a leaked refresh token | `/token` | rotate it once; the owner's next refresh then trips reuse detection (§6) | a silent, lasting second copy |
| Anyone with a shell on ARCADE as the owner's user (the owner, or Claude over SSH, F-029) | the grant store, `flynnosd grants`, the hub socket | everything a grant gives, already, through stdio | owner level (still needs the owner key, F-015 §6) |
| Cloudflare | TLS plaintext at the edge | see traffic | tokens at rest (only hashes are stored) |

Threats and answers:

1. **Unauthorised grant** (any Claude user adds our URL as a connector). Answer:
   the consent gate needs owner proof outside MCP (§5). The requested scopes are
   only a ceiling; the owner picks agent, write or not, and lifetime.
2. **Phishing the owner into approving someone else's request.** Answer: the
   page and `grants pending` show the same short request id, client name,
   redirect host, scopes and age; the owner approves only a request he just
   started. At most 3 requests are pending at once; each expires in 5 minutes.
3. **Code or token theft in transit.** PKCE S256 is mandatory (`plain` is
   refused); authorization codes live 60 s, are single use, and a reused code
   revokes everything issued from it. Redirect URIs match the allowlist exactly
   (§4). The authorization response carries `iss` (RFC 9207) against mix-up.
4. **Token replay at another server / confused deputy.** Every code and token is
   bound to `resource = https://mcp.plotnode.io/mcp` (RFC 8707); `/token` and
   `/mcp` check it exactly. The server never forwards a client's token anywhere
   (no pass-through).
5. **Stolen refresh token.** Rotation on every use; reuse of a rotated token
   kills the grant (§6). Absolute grant lifetime cap.
6. **Session hijack.** An `Mcp-Session-Id` is bound to the grant that created
   it; a request with another grant's token on that session is refused, and a
   revoked grant's sessions are closed.
7. **Scope escalation.** A read-only grant can never obtain `flynnos:write`; a
   `tools/call` to a write tool with a read token gets 403
   `insufficient_scope` at the HTTP layer, and the kernel's existing
   `read_only` refusal stays underneath.
8. **CSRF and clickjacking on the consent page.** The pending request is bound
   to a `__Host-` cookie (Secure, HttpOnly, SameSite=Strict); POSTs need a
   matching `Origin`; `frame-ancestors 'none'`, `X-Frame-Options: DENY`, a
   strict CSP with no scripts.
9. **Brute force.** One-time code: 40 bits, 5 tries, 5 minutes, then the
   request dies. Tokens: 256 bits. Rate limits per token and on the
   unauthenticated endpoints (§8).
10. **SSRF through CIMD.** The server does not fetch client metadata documents
    in v1: allowlisted clients are pinned in config (§4).
11. **Grant store disclosure** (backups, `flynnosd export`). Only SHA-256 hashes
    of tokens and codes are stored; 256-bit tokens make the hashes useless.
12. **Abuse by a shell holder on ARCADE.** Such a holder can approve a grant.
    This adds no new power (the same user can already run `flynnos-mcp` over
    SSH as any agent name), but it adds **reach and persistence**: a token that
    works from anywhere and outlives an SSH key. Answer: every approval is a
    pinned I/O TOWER entry, `grants list` shows all live grants, grants have a
    hard lifetime, and the passkey path (§5.3) removes this hole. Flagged as
    question Q1.
13. **Logs leaking secrets.** No token, code or cookie value is ever logged;
    logs carry the grant id and an 8-hex prefix of the token hash. The I/O TOWER
    redactor gets the token prefixes as patterns.

**Cloudflare is a second layer only.** Every check above is in the server. If
the tunnel's WAF, IP and Access rules were all removed, the server must still be
safe; the conformance tests run with no Cloudflare at all.

## 4. Clients: CIMD allowlist, DCR off

- No `registration_endpoint`; DCR is off. Unknown `client_id` → an error page
  (never a redirect to an unverified URI), audited with the `client_id` so the
  owner can add it.
- Allowlist in the config file (F-017, TOML), one entry per client:
  `client_id` (the exact CIMD URL), display name, allowed `redirect_uris`
  (exact strings), and `enabled`.
  - **Claude (hosted)**: on by default. Redirect
    `https://claude.ai/api/mcp/auth_callback`. The exact `client_id` URL Claude
    presents is confirmed against Claude's connector docs while building phase
    2 and pinned then.
  - **Claude Code (localhost)**: optional, off by default (Claude Code uses
    stdio over SSH, F-029). Redirect `http://localhost:{port}/callback` and
    `http://127.0.0.1:{port}/callback`, any port (RFC 8252 §7.3). Note: an edge
    IP rule for Anthropic's range would block this client; it needs its own
    rule if turned on.
- Pinned, not fetched: v1 makes no outbound request. A later version may fetch
  the document and compare it to the pin.
- Public clients only: `token_endpoint_auth_methods_supported = ["none"]`;
  PKCE is the proof.

## 5. The consent gate (owner proof outside MCP)

### 5.1 Flow (one-time code, phase 2)

1. Claude opens `GET /authorize?response_type=code&client_id=…&redirect_uri=…
   &code_challenge=…&code_challenge_method=S256&resource=https://mcp.plotnode.io/mcp
   &scope=flynnos:read%20flynnos:write&state=…`.
2. The server checks: client allowlisted and enabled; redirect URI exact;
   S256; `resource` exact; scopes known. A bad client or redirect → error page.
   Anything else bad → error redirect with `state` and `iss`.
3. It creates a **pending request** (random id; short display id like `K7Q-4MD`;
   client, redirect, PKCE challenge, requested scopes, `state`, created, expiry
   5 min, tries 0), sets the cookie, and shows a page: "Claude wants read and
   write access. Request `K7Q-4MD`. On ARCADE run
   `flynnosd grants approve K7Q-4MD`, then type the code here." The page has a
   Deny button.
4. The owner, on ARCADE (from the Mac over SSH), runs
   `flynnosd grants approve K7Q-4MD [--agent claude-web] [--write] [--days 90]`.
   The CLI shows the request's details and asks to confirm, then prints a code
   like `8F3K-2QWD` (Crockford base32, 40 bits). Defaults: agent from the
   client's display name, **read-only**, 90 days. The owner's choice is the
   grant; the requested scopes are only a ceiling.
5. The owner types the code on the page. `POST /authorize/confirm` checks the
   cookie, `Origin`, the request is live, the code hash, and counts the try.
   On success: grant created, auth code issued (60 s, single use),
   `302` to `redirect_uri?code=…&state=…&iss=https://mcp.plotnode.io`.
6. Claude calls `/token` (§6).

Deny, expiry or 5 wrong codes → `error=access_denied` redirect, audited.

### 5.2 Why the code goes from ARCADE to the browser

The code is shown only on ARCADE, so typing it proves the browser user can run
commands there. The other direction (page shows a code, owner confirms it on
ARCADE) is weaker: it invites approving whatever code a phisher sends.

### 5.3 Passkey (later)

The consent page asks for a WebAuthn assertion from the owner's passkey (Face
ID / Touch ID), matching F-015 §6. The first passkey is enrolled with one
one-time code from `flynnosd grants enroll`; after that, adding a passkey
needs an existing one, and the code path can be turned off. Verifying ES256
needs a pure-Rust P-256 crate; that dependency is its own decision when we get
there.

## 6. Tokens and the grant store

- **Format:** opaque, 32 random bytes from the OS, base64url, with prefixes
  `fos_at_` (access) and `fos_rt_` (refresh) so secret scanning can spot them.
  No JWTs: opaque tokens make revocation instant and need no signing keys.
- **Stored hashed:** SHA-256 (`disc-sha256`, std only). Lookup is by hash.
- **Access token:** 1 hour. **Refresh token:** 30 days, sliding, rotated on
  every use, never past the grant's hard expiry (default 90 days, the owner's
  pick, max 365).
- **Rotation and reuse:** a refresh returns a new pair and retires the old
  refresh token. Using a retired refresh token revokes the whole grant and
  returns `invalid_grant` (audited, pinned), except a 30-second grace for the
  immediately previous token (Claude retries after a lost response): inside the
  grace it gets a fresh pair and the pair issued a moment earlier is revoked.
  Dead, expired or revoked → `invalid_grant`, which tells Claude to reconnect.
- **`/token`:** `application/x-www-form-urlencoded` only; grants
  `authorization_code` (with `code_verifier`, `redirect_uri`, `client_id`,
  `resource`) and `refresh_token` (with `client_id`, optional `resource` that
  must match, optional `scope` that may only narrow). JSON answers with
  `Cache-Control: no-store`. Errors per RFC 6749 §5.2.
- **Grant:** `{id, agent, read_only, scopes, resource, client_id, created,
  expires, approved_by: "code" | "passkey", refresh_hash, refresh_prev_hash,
  refresh_rotated_at, access: [{hash, expires}], revoked}`.
- **Scopes:** `flynnos:read` (brief, find, get, history, plan) and
  `flynnos:write` (apply, claim, release, comment; any tool with
  `write: true` in `tools.rs`). `read_only = true` grants can only ever hold
  `flynnos:read`.

### 6.1 Where the grants live: a sidecar file, not the ledger

`<data dir>/auth/grants.json` (dir 0700, file 0600), written atomically
(temp file, fsync, rename) under an exclusive `File::lock`; readers take a
shared lock. The server caches it and re-reads when its generation counter
changes (checked on every request, so a revocation is instant).

Why not the ledger:
- Tokens rotate every hour per client. In the ledger that is a tamper-evident
  record per refresh, forever, for data with no history value.
- Token hashes are secrets-adjacent; the ledger is exported, shown in history
  and read by agents. The grant store is read by nobody but the AS and the
  `grants` command.
- The kernel stays out of auth: TRON writes items; the AS writes grants.

What the ledger still sees: every write keeps its agent and session as today,
now taken from the grant, so "who changed what" stays answerable. Grant
lifecycle events (approved, revoked, reuse detected) go to I/O TOWER as
persisted entries (§7).

Export: `flynnosd export` includes `auth/`; only hashes are in it. Import of an
archive brings grants back; `flynnosd grants revoke --all` is the reset.

### 6.2 Revocation

- Local: `flynnosd grants list` (id, agent, client, read/write, created, last
  used, expires), `grants revoke <id>`, `grants revoke --all`.
- RFC 7009 `POST /revoke` (form-urlencoded, `token`, optional
  `token_type_hint`, `client_id`): revoking a refresh token revokes the grant;
  revoking an access token revokes that token. Always `200` for unknown tokens.
- A revoked grant's MCP sessions are closed.

## 7. RS behaviour on `/mcp` and audit

- No or bad `Authorization` → `401` with
  `WWW-Authenticate: Bearer resource_metadata="https://mcp.plotnode.io/.well-known/oauth-protected-resource/mcp", scope="flynnos:read"`;
  expired or revoked adds `error="invalid_token"`.
- A `tools/call` for a write tool with a token lacking `flynnos:write` →
  `403` with `error="insufficient_scope", scope="flynnos:write"`. The body is
  inspected only for `method` and `params.name`.
- Identity: the hub hello gets `agent = grant.agent`,
  `session = <grant id>.<mcp session>`, `read_only = grant.read_only`.
- Metadata (RFC 9728) at `/.well-known/oauth-protected-resource/mcp` and the
  root form: `resource`, `authorization_servers: ["https://mcp.plotnode.io"]`,
  `scopes_supported`, `bearer_methods_supported: ["header"]`.
- AS metadata (RFC 8414) at `/.well-known/oauth-authorization-server`:
  `issuer`, the three endpoints, `response_types_supported: ["code"]`,
  `grant_types_supported: ["authorization_code", "refresh_token"]`,
  `code_challenge_methods_supported: ["S256"]`,
  `token_endpoint_auth_methods_supported: ["none"]`,
  `revocation_endpoint_auth_methods_supported: ["none"]`, `scopes_supported`,
  `client_id_metadata_document_supported: true`,
  `authorization_response_iss_parameter_supported: true`. No
  `registration_endpoint`.

Audit: every event goes to I/O TOWER under source `flynnos.auth` (auth events)
and `flynnos.mcp` (calls), with grant id, agent, client, token-hash prefix and
outcome; never secrets. Events: `authorize.start`, `authorize.rejected`,
`pending.created`, `pending.expired`, `grant.approved` (warn, persisted and
pinned until acked), `code.wrong`, `consent.denied`, `token.issued`,
`token.refreshed`, `refresh.reuse` (error, pinned), `grant.revoked` (warn),
`rs.unauthorized`, `rs.insufficient_scope`, `rs.rate_limited`,
`identity.header_ignored`, and one `mcp.call` per tool call (tool, ok or error
code). When the front end runs inside GRID it uses GRID's bus; as a separate
`flynnos-mcp` it writes the same records as JSON lines to its log, which
GRID's I/O TOWER reads.

## 8. Rate limits (server side)

Token buckets in memory, per process:
- `/mcp`: per access token 120 requests/min, burst 30; per grant the same.
- `/token`: per grant 10/min; all failures together 60/min.
- `/authorize`: at most 3 live pending requests; 20 new per hour in total.
- `/authorize/confirm`: 5 tries per pending request (then it dies).
- Over the limit → `429` with `Retry-After`, audited.

The client IP is not used for security decisions: behind the tunnel every
request comes from `127.0.0.1`, and `CF-Connecting-IP` is logged only.

## 9. Cloudflare (owner's side, second layer)

Suggested, none required for safety: a named tunnel to `127.0.0.1:PORT`;
`/mcp`, `/token`, `/revoke` only from Anthropic's published egress range
(see the research doc; check before use); Cloudflare Access (email
code) in front of `/authorize*`; one rate-limit rule; WAF managed rules on. The
owner sets these up; this work writes a short checklist in phase 3.

## 10. Code plan

Phase 2 (after review of this doc), small PRs, each green before the next:

1. Config and `--public-url` mode; startup refusals (§2); metadata endpoints;
   401 with `WWW-Authenticate`.
2. Grant store (`auth/grants.json`, locking, hashing) and `flynnosd grants
   list|pending|approve|revoke`.
3. `/authorize`, consent page, `/authorize/confirm` (PKCE S256, resource, CIMD
   allowlist, cookie, Origin, code tries).
4. `/token` (code and refresh, rotation, grace, `invalid_grant`) and `/revoke`.
5. RS: token → grant → hub hello identity; 403 `insufficient_scope`; session
   binding; rate limits; audit events.
6. Conformance tests in CI on localhost only: the full flow with a fake client;
   wrong PKCE, wrong resource, wrong redirect, unknown client, code reuse,
   refresh reuse inside and outside the grace, revoked and expired tokens,
   read token on a write tool, session bound to another grant, rate limits,
   header-identity ignored, metadata shape, no secrets in logs. stdio tests
   unchanged.

Dependencies: none new expected. axum, tokio and rmcp are already in
`flynnos-mcp`; form parsing is a few lines by hand (axum's `form`
feature would pull in `serde_urlencoded`, not in the tree today); SHA-256 from `disc-sha256`; random
bytes from the OS source TRON already uses; HTML is static templates with
escaping. Anything else passes `cargo deny` with a reason.

Phase 3 (owner's part): tunnel and rules, add the connector read-only first,
then write. Later: passkey (§5.3).

## 11. Questions for the owner

- **Q1.** Until passkeys exist, the one-time code from `flynnosd grants approve`
  is the owner proof, so anyone with a shell on ARCADE as the owner's user
  (including Claude over SSH) could approve a grant. OK for now, with every
  approval pinned in I/O TOWER? Recommendation: yes; it adds reach, not power,
  and passkeys close it.
- **Q2.** Keep grants in a sidecar file (`auth/grants.json`) rather than the
  ledger? Recommendation: yes (§6.1).
- **Q3.** New grants default to read-only and 90 days, with `--write` and
  `--days` to change? Recommendation: yes.
- **Q4.** Allow a 30-second grace for reusing the previous refresh token?
  Recommendation: yes; without it a lost response forces a reconnect.
- **Q5.** Claude Code over localhost OAuth stays off by default (Claude Code
  keeps using SSH)? Recommendation: yes.
