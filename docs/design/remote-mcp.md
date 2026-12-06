# Remote MCP with OAuth: threat model and design (v2)

Status: **approved to build** (owner, 2026-12-06), with the owner's answers to
the v1 questions folded in (§11). Builds design A from the research in
`docs/research/remote-mcp/oauth-free.md` (#151, FT-13) on the host
`mcp.plotnode.io`. The Cloudflare side (DNS, tunnel, rules) is the owner's;
this work only builds and tests code on localhost. Nothing here exposes
anything to the internet.

Inputs: F-007 (agent identity is self-asserted until per-agent auth), F-015 §6
(owner proof is never self-asserted; MCP never stamps owner level) and §8
(audit under everything), F-017 (one TOML config), F-023 (few tools), F-029
(FlynnOS on ARCADE, reached over SSH for now). Specs: MCP authorization
2026-07-28, RFC 9728 (protected resource metadata), RFC 8414 (AS metadata),
RFC 7636 (PKCE), RFC 8707 (resource indicators), RFC 7009 (revocation),
RFC 9207 (`iss` in the authorization response), RFC 8252 (loopback redirects),
OAuth 2.1 and the OAuth security BCP (RFC 9700), Client ID Metadata Documents
(CIMD).

Words: **RS** = the resource server (`/mcp`). **AS** = the authorization server
(`/authorize`, `/token`, `/revoke`). Both are one process on one hostname.
**Client** = an app that connects (Claude, Claude Code, later Grok), named by
its `client_id`. **Grant** = the owner's approval of one client; it owns one
live refresh token and its access tokens. **Owner** = the human with USER
RIGHTS (F-015 §1).

---

## 1. Goal and non-goals

Goal: Claude on the web, the phone and Cowork reaches FlynnOS on ARCADE through
`https://mcp.plotnode.io/mcp` as one named agent, with the access level the
owner picked for that client, approved once and revocable at once.

Non-goals:
- Owner level over MCP. A remote token is always an **Agent** principal. No
  scope grants owner-only actions; no remote path stamps owner level or USER
  RIGHTS (F-015 §6 stays true).
- A LAN listener. F-007's stage-2 rule still applies to any LAN bind.
- Changing stdio. `flynnos-mcp` over stdio (and over SSH, F-029) is unchanged.
- App Safety (runtime safety of the robot); that is `docs/app-safety/`, later.

## 2. Shape

```
Claude (Anthropic cloud) ──HTTPS──▶ Cloudflare edge ──tunnel──▶ cloudflared (ARCADE)
                                    (2nd layer only)                 │ http://127.0.0.1:PORT
                                                                     ▼
 GRID (flynnosd) [remote] ┌───────────────────────────────────────────────────────────┐
                          │ /.well-known/oauth-protected-resource[/mcp]   (RFC 9728)   │
 flynnos_mcp::remote      │ /.well-known/oauth-authorization-server       (RFC 8414)   │
 (router)                 │ /authorize  /authorize/confirm  /token  /revoke            │
                          │ /mcp  ← bearer → grant → {agent, scopes} → same kernel     │
                          └──────────────┬──────────────────────────┬──────────────────┘
                                         │ TRON (one writer)         │ file lock
                                         ▼                           ▼
                                       ledger            /var/lib/flynnos/auth/ (0700)
                                                                     ▲
                                  flynnosd grants set-pin | list | revoke | pending | approve
```

- **GRID serves it.** The remote endpoints are a router in the library
  (`flynnos_mcp::remote`) that GRID (`flynnosd`, which owns the kernel) serves
  when the config has a `[remote]` section. It shares GRID's kernel, I/O TOWER
  bus and RECOGNIZER, like the hub socket does. (v1 had a separate front end
  talking to the hub; serving it in GRID is simpler and keeps one writer.)
- **Identity comes only from the token.** The auth layer puts the grant's
  identity (agent, session, scopes) on the request; the MCP handler uses it and
  ignores the `x-flynnos-agent` / `x-flynnos-session` headers (a mismatch is
  audited). There is no static bearer token in this mode.
- **Loopback bind only.** `[remote].listen` must be a loopback address; GRID
  refuses anything else. TLS is the tunnel's job.
- **Host and Origin checks stay on:** allowed host is the host of
  `public_url` (DNS-rebinding guard); `Origin` is checked on the browser POSTs.
- Config (F-017):

  ```toml
  [remote]
  enabled = true
  listen = "127.0.0.1:8790"            # loopback only
  public_url = "https://mcp.plotnode.io"

  [[remote.client]]                    # one entry per client app
  client_id = "https://claude.ai/…"    # the exact CIMD URL (pinned when built)
  name = "Claude"
  agent = "claude"                     # the agent name its grant writes as
  redirect_uris = ["https://claude.ai/api/mcp/auth_callback"]
  scopes = ["flynnos:read", "flynnos:write"]   # the most it can ever get
  preselect = ["flynnos:read", "flynnos:write"] # ticked on the consent page
  enabled = true

  [[remote.client]]
  client_id = "…"                      # Claude Code's CIMD URL
  name = "Claude Code"
  agent = "claude-code"
  redirect_uris = ["http://localhost/callback", "http://127.0.0.1/callback"]  # any port
  scopes = ["flynnos:read", "flynnos:write"]
  preselect = ["flynnos:read"]
  enabled = false                      # built and tested, shipped off
  ```

  Adding Grok later is one more `[[remote.client]]` entry with, say,
  `scopes = ["flynnos:read"]`.

## 3. Threat model

Assets: the ledger (items, history, claims), the ability to write as an agent,
the owner PIN, and the grant store.

Who can reach what:

| Actor | Reaches | Can do without a grant | Must never get |
|---|---|---|---|
| Anyone on the internet | metadata, `/authorize`, `/token`, `/revoke`, `/mcp` (via the tunnel) | read public metadata; open a consent page (rate limited); get 401s | a code, a token, any ledger data |
| Any other Claude user | the same, through Anthropic's cloud, with Claude's real `client_id` | reach the consent page | a grant (needs the owner PIN) |
| A client acting for the owner (Claude and all its subagents) | `/mcp` with its grant | what the grant's scopes allow | more scopes than the grant; another grant's session; owner level |
| A holder of a leaked access token | `/mcp` until expiry or revocation | what the grant allows, for at most 1 h | a refresh, other grants, owner level |
| A holder of a leaked refresh token | `/token` | rotate it; the owner's client's next refresh then trips reuse detection (§6) | a silent, lasting second copy |
| A shell as the owner's login user on ARCADE (the owner, or Claude over SSH, F-029) | stdio MCP, as today | everything stdio gives | the PIN or its hash (the auth dir belongs to the service user, 0700) |
| A shell as the service user or root | everything | — | (out of scope: that is the whole machine) |
| Cloudflare | TLS plaintext at the edge | see traffic, including a PIN typed on the consent page | tokens at rest (only hashes are stored) |

Threats and answers:

1. **Unauthorised grant.** Claude's `client_id` is the same for every Claude
   user, so anyone can add our URL as a connector and reach the consent page.
   Answer: **every** `/authorize` needs the owner PIN, even for a client that
   is already approved. "Approved once per client" means one grant per client
   that is then used silently by everything behind that connector, not that
   later consent pages skip the PIN. A new approval replaces that client's old
   grant.
2. **PIN guessing.** Answer: a per-request limit (5 tries, then the consent
   request dies), a global lockout (5 wrong PINs → locked 15 minutes, doubling
   on each further lockout up to 24 hours, reset by a correct PIN or by
   `flynnosd grants unlock`), at most 3 open consent requests, and every wrong
   PIN audited. The lockout state is in the grant store, so a restart does not
   reset it. A lockout blocks only new approvals; live grants keep working.
3. **PIN phishing.** A look-alike page could ask the owner for the PIN. Answer:
   the owner types the PIN only on `mcp.plotnode.io`; the page shows the
   client's name and the redirect host; the PIN alone does nothing without the
   real consent flow, and the lockout limits what a phisher can try. Passkeys
   (§5.3) remove this risk later.
4. **Offline cracking of the PIN hash.** Answer: Argon2id (memory-hard), the
   file is the service user's and excluded from exports and the PIN must be at
   least 8 characters. A short numeric PIN is still weak against an offline
   attacker who has the file; `set-pin` warns about digits-only PINs under 10
   characters.
5. **Code or token theft in transit.** PKCE S256 is mandatory (`plain` is
   refused); authorization codes live 60 s, are single use, and a reused code
   revokes everything issued from it. Redirect URIs match the allowlist exactly
   (loopback clients: any port, RFC 8252 §7.3). The authorization response
   carries `iss` (RFC 9207).
6. **Token replay at another server / confused deputy.** Every code and token
   is bound to `resource = <public_url>/mcp` (RFC 8707); `/token` and `/mcp`
   check it exactly. The server never forwards a client's token (no
   pass-through).
7. **Stolen refresh token.** Rotation on every use; reuse beyond the grace
   (§6) kills the grant. Refresh tokens expire after 30 days unused.
8. **Session hijack.** An `Mcp-Session-Id` is bound to the grant that created
   it; another grant's token on that session is refused, and a revoked grant's
   sessions are closed.
9. **Scope escalation.** A grant never holds more than its client's configured
   maximum, and the consent page can only narrow. A `tools/call` the token's
   scopes do not cover gets 403 `insufficient_scope` at the HTTP layer, and the
   kernel's read-only refusal stays underneath.
10. **CSRF and clickjacking on the consent page.** The consent request is bound
    to a `__Host-` cookie (Secure, HttpOnly, SameSite=Strict); POSTs need a
    matching `Origin`; `frame-ancestors 'none'`, `X-Frame-Options: DENY`, a
    strict CSP with no scripts.
11. **SSRF through CIMD.** v1 does not fetch client metadata documents: clients
    are pinned in config (§4).
12. **Grant store disclosure.** Tokens and codes are stored only as SHA-256
    hashes (256-bit tokens), the PIN only as Argon2id; the auth dir is the
    service user's, mode 0700, and `flynnosd export` leaves it out.
13. **Logs leaking secrets.** No token, code, PIN or cookie value is ever
    logged; logs carry the grant id and an 8-hex prefix of a token's hash. The
    I/O TOWER redactor gets the token prefixes as patterns.

**Cloudflare is a second layer only.** Every check above is in the server. If
the tunnel's WAF, IP and Access rules were all removed, the server must still
be safe; the conformance tests run with no Cloudflare at all.

## 4. Clients: CIMD allowlist, DCR off

- No `registration_endpoint`; DCR is off. Unknown or disabled `client_id` → an
  error page (never a redirect to an unverified URI), audited with the
  `client_id` so the owner can add it.
- One `[[remote.client]]` entry per client (§2): exact `client_id`, display
  name, agent name, exact `redirect_uris`, maximum `scopes`, `preselect`,
  `enabled`. The config is checked at start: owner-only or unknown scopes,
  `preselect` outside `scopes`, a non-https redirect (other than loopback),
  or duplicate ids refuse to start.
- **Claude (hosted)**: on. Redirect `https://claude.ai/api/mcp/auth_callback`.
  Preselects full agent (read + write).
- **Claude Code (localhost)**: built and tested in CI, shipped `enabled =
  false`. Redirects `http://localhost:{port}/callback` and
  `http://127.0.0.1:{port}/callback`, any port. Preselects read-only. An edge
  IP rule for Anthropic's range would block it; it needs its own rule if turned
  on.
- Any other client (Grok later): preselects read-only.
- Pinned, not fetched: v1 makes no outbound request.
- Public clients only: `token_endpoint_auth_methods_supported = ["none"]`;
  PKCE is the proof.

## 5. The consent gate (owner PIN)

### 5.1 The PIN

`flynnosd grants set-pin` (run on ARCADE as the service user) asks for a PIN
twice without echo and stores an Argon2id hash (PHC string, m=19 MiB, t=2, p=1)
in the auth dir. Claude never sees or stores it. Changing the PIN does not
touch live grants. Without a PIN, the consent page refuses every request.

### 5.2 Flow

1. The client opens `GET /authorize?response_type=code&client_id=…&redirect_uri=…
   &code_challenge=…&code_challenge_method=S256&resource=<public_url>/mcp
   &scope=…&state=…`.
2. The server checks: client allowlisted and enabled; redirect URI allowed;
   S256; `resource` exact; requested scopes known (unknown → `invalid_scope`).
   A bad client or redirect → error page. Anything else bad → error redirect
   with `state` and `iss`.
3. It records a **consent request** (random id, short display id like
   `K7Q-4MD`, client, redirect, PKCE challenge, `state`, expiry 5 min, tries 0),
   sets the cookie, and shows the page: the client's name and redirect host, a
   checkbox per scope the client may get (preselected as configured; the
   client's requested scopes are shown, not obeyed), a PIN field, Approve and
   Deny.
4. `POST /authorize/confirm`: cookie, `Origin`, request live, lockout, PIN
   (Argon2id verify), chosen scopes ⊆ client maximum. On success: the client's
   old grant (if any) is revoked, a new grant is made, an auth code is issued
   (60 s, single use), `302` to `redirect_uri?code=…&state=…&iss=<public_url>`.
5. The client calls `/token` (§6). From then on everything behind that
   connector (Claude and all its subagents, on every surface) uses this grant;
   refresh renews it silently until it is revoked or left unused for 30 days.

Deny, expiry or 5 wrong PINs on one request → `error=access_denied` redirect,
audited.

Optional local alternative: `flynnosd grants pending` lists open consent
requests; `flynnosd grants approve <display id> [--scopes …]` approves one from
the shell (as the service user) instead of the PIN; the page, on its next
submit or reload, then redirects. This is for when the PIN is locked out or not
set.

### 5.3 Passkey (later)

The consent page asks for a WebAuthn assertion from the owner's passkey (Face
ID / Touch ID), matching F-015 §6, and can then replace the PIN. Verifying
ES256 needs a pure-Rust P-256 crate; that dependency is its own decision.

## 6. Tokens, scopes and the grant store

- **Format:** opaque, 32 random bytes from the OS, base64url, with prefixes
  `fos_at_` (access), `fos_rt_` (refresh) and `fos_ac_` (auth code), so secret
  scanning can spot them. No JWTs: opaque tokens make revocation instant and
  need no signing keys.
- **Stored hashed:** SHA-256 (`disc-sha256`, std only). Lookup is by hash.
- **Access token:** 1 hour. **Refresh token:** 30 days from its issue, rotated
  on every use, so a client in use stays connected until revoked.
- **Rotation and reuse:** a refresh returns a new pair and retires the old
  refresh token. Reusing the **immediately previous** refresh token is allowed
  **up to 3 times within 30 seconds** of the rotation (a client retrying after
  a lost response); each such reuse issues a fresh pair and revokes the pair
  issued before it, so only one pair is ever live. Any other reuse (an older
  token, a 4th reuse, or after 30 s) revokes the whole grant and returns
  `invalid_grant` (audited, pinned). Dead, expired or revoked → `invalid_grant`,
  which tells the client to reconnect.
- **`/token`:** `application/x-www-form-urlencoded` only; grants
  `authorization_code` (with `code_verifier`, `redirect_uri`, `client_id`,
  `resource`) and `refresh_token` (with `client_id`, optional `resource` that
  must match, optional `scope` that may only narrow the access token). JSON
  answers with `Cache-Control: no-store`. Errors per RFC 6749 §5.2.
- **Grant:** `{id, client_id, agent, scopes, resource, created, last_used,
  approved_by: "pin" | "local", refresh: {hash, prev_hash, rotated_at,
  grace_used, expires}, access: [{hash, expires}], revoked}`. One live grant per
  client.

### 6.1 Scopes

A registry of scopes, each mapped to the tool calls it allows (the per-tool
scope idea from IsoKron):

| Scope | Allows |
|---|---|
| `flynnos:read` | every read tool: `brief`, `find`, `get`, `history`, `plan` |
| `flynnos:write` | every write tool (`write: true` in `tools.rs`): `apply`, `claim`, `release`, `comment`; needs `flynnos:read` |
| `<area>:read`, `<area>:write` (e.g. `tickets:write`, `logs:read`) | the same tools, limited to one area (an item kind or an `@` view) |

- "Full agent" = `flynnos:read` + `flynnos:write`. It is still an Agent: owner
  actions (owner cancel, answering Flynn-only fields, F-025/F-026, anything
  needing USER RIGHTS) are not in any scope and cannot be granted.
- **Area scopes** are in the registry and the config syntax from the start, but
  enforcing them needs the kernel to check the area of every item a call reads
  or writes. Until that PR lands, the config check refuses area scopes in a
  client's `scopes`, so nothing can be granted that is not enforced.
- Enforcement is two layers: the HTTP layer answers 403 `insufficient_scope`
  for a `tools/call` the token cannot make, and the kernel call itself is made
  with the grant's scopes (read-only when there is no write scope), so a gap in
  the first layer is still refused.

### 6.2 Where the grants live

`/var/lib/flynnos/auth/` (that is, `<data dir>/auth/`; dir 0700, files 0600,
owned by the service user): `grants.json` (grants, consent requests, auth
codes, PIN lockout state) and `pin` (the Argon2id hash). Writes are atomic
(temp file, fsync, rename) under an exclusive `File::lock`; readers take a
shared lock. The server re-reads the file when it changes (checked on every
request), so a revocation from the shell is instant.

Not in the ledger, because tokens rotate every hour per client (a
tamper-evident record per refresh, forever, for data with no history value),
token hashes are secrets-adjacent while the ledger is exported and read by
agents, and the kernel should stay out of auth. The ledger still records the
agent and session of every write, now taken from the grant. Grant lifecycle
events go to I/O TOWER (§7).

`flynnosd export` leaves `auth/` out; an imported data dir starts with no grants
and no PIN.

### 6.3 Revocation

- Local: `flynnosd grants list` (id, client, agent, scopes, created, last used,
  refresh expiry), `grants revoke <id>`, `grants revoke --all`.
- RFC 7009 `POST /revoke` (form-urlencoded, `token`, optional
  `token_type_hint`, `client_id`): revoking a refresh token revokes the grant;
  revoking an access token revokes that token. Always `200` for unknown tokens.
- A revoked grant's MCP sessions are closed.

## 7. RS behaviour on `/mcp` and audit

- No or bad `Authorization` → `401` with
  `WWW-Authenticate: Bearer resource_metadata="<public_url>/.well-known/oauth-protected-resource/mcp", scope="flynnos:read"`;
  expired or revoked adds `error="invalid_token"`.
- A `tools/call` not covered by the token's scopes → `403` with
  `error="insufficient_scope", scope="<needed>"`. The body is read only for
  `method` and `params.name`.
- Identity: `agent = grant.agent`, `session = <grant id>` (plus the MCP
  session id in activity), scopes from the token.
- Metadata (RFC 9728) at `/.well-known/oauth-protected-resource/mcp` and the
  root form: `resource`, `authorization_servers: [<public_url>]`,
  `scopes_supported`, `bearer_methods_supported: ["header"]`.
- AS metadata (RFC 8414) at `/.well-known/oauth-authorization-server`: `issuer`,
  the three endpoints, `response_types_supported: ["code"]`,
  `grant_types_supported: ["authorization_code", "refresh_token"]`,
  `code_challenge_methods_supported: ["S256"]`,
  `token_endpoint_auth_methods_supported: ["none"]`,
  `revocation_endpoint_auth_methods_supported: ["none"]`, `scopes_supported`,
  `client_id_metadata_document_supported: true`,
  `authorization_response_iss_parameter_supported: true`. No
  `registration_endpoint`.

Audit: every event goes to GRID's I/O TOWER under source `flynnos.auth` with
grant id, client, agent, token-hash prefix and outcome, never secrets.
Events: `authorize.start`, `authorize.rejected`, `consent.created`,
`consent.expired`, `consent.denied`, `pin.wrong` (warn), `pin.locked` (error,
pinned), `grant.approved` (warn, persisted and pinned until acked),
`grant.replaced`, `token.issued`, `token.refreshed`, `refresh.grace`,
`refresh.reuse` (error, pinned), `grant.revoked` (warn), `rs.unauthorized`,
`rs.insufficient_scope`, `rs.rate_limited`, `identity.header_ignored`. Tool
calls are already recorded by LIGHTCYCLE with the agent and session, which now
come from the grant.

## 8. Rate limits (server side)

Token buckets in memory:
- `/mcp`: per grant 120 requests/min, burst 30.
- `/token`: per grant 10/min; all failures together 60/min.
- `/authorize`: at most 3 open consent requests; 20 new per hour in total.
- PIN: 5 tries per consent request and the global lockout (§3, threat 2).
- Over a limit → `429` with `Retry-After`, audited.

The client IP is not used for security decisions: behind the tunnel every
request comes from `127.0.0.1`, and `CF-Connecting-IP` is logged only.

## 9. Cloudflare (owner's side, second layer)

Suggested, none required for safety: a named tunnel to `[remote].listen`;
`/mcp`, `/token`, `/revoke` only from Anthropic's published egress range (see
the research doc; check before use); WAF managed rules; one rate-limit rule.
Cloudflare Access in front of `/authorize*` is optional now that the PIN is the
gate. A short checklist comes with the last PR.

## 10. Code plan

Small PRs, each green before the next:

1. `flynnos-auth` crate (pure, no I/O but the store file): scopes registry,
   client config and redirect matching, tokens and hashing, PKCE, PIN hashing
   (Argon2id), grant store with locking, the OAuth state machine (consent,
   code, refresh with grace, revoke, access check, lockout), rate limiter.
   Unit tests with an injected clock and RNG.
2. `flynnosd grants set-pin | unlock | list | revoke | pending | approve`;
   `export` leaves `auth/` out; `[remote]` config parsing and checks.
3. `flynnos_mcp::remote`: metadata, 401, `/authorize` and consent page,
   `/authorize/confirm`, `/token`, `/revoke`; RS bearer check → identity and
   scopes on the request; the handler and kernel call honour them; 403
   `insufficient_scope`; session binding; rate limits; audit.
4. GRID serves the router when `[remote]` is set; conformance tests in CI on
   localhost only: the whole flow with a fake hosted client and a fake
   Claude Code loopback client, wrong PKCE/resource/redirect, unknown or
   disabled client, code reuse, refresh reuse inside and past the grace,
   revoked and expired tokens, read token on a write tool, session bound to
   another grant, PIN lockout, header identity ignored, metadata shape, no
   secrets in logs. stdio tests unchanged.
5. Area scopes enforced in the kernel call path; the config check then allows
   them.

Dependency: `argon2` (RustCrypto, MIT/Apache, pure Rust; brings `blake2`,
`password-hash`, `base64ct`) for the PIN, in `flynnos-auth` only. Everything
else is in the tree: axum, tokio and rmcp in `flynnos-mcp`, SHA-256 from
`disc-sha256`, `toml` in `flynnosd`. Form parsing is a few lines by hand; HTML
is static templates with escaping.

Owner's part, later: set the PIN, tunnel and rules, add the connector.

## 11. Owner answers (2026-12-06)

- **Q1** Approval is once per client app; everything behind that connector
  shares the grant and refreshes silently until revoked. Consent needs an owner
  PIN set once with `flynnosd grants set-pin` (Argon2id; Claude never knows
  it), typed on the consent page, with attempt limits and lockout. The
  per-request shell approval stays as an optional local alternative.
- **Q2** Grants live on ARCADE under `/var/lib/flynnos/auth/` (0700 dir, 0600
  files, service user only), outside the ledger, excluded from exports.
- **Q3** No global default: the consent page picks the access level per client,
  preselecting full agent (read + write, never owner) for Claude and read-only
  for others. Scopes are per client, with narrower area scopes for later
  clients such as Grok.
- **Q4** Refresh reuse: up to 3 reuses within 30 s, then reuse revokes the grant.
- **Q5** Claude Code's localhost OAuth is built and tested in CI, shipped
  disabled in config.

Note on Q1: Claude's `client_id` is shared by all Claude users, so the PIN is
asked on every consent page, including a re-connect of an approved client;
"once" means the grant, not a consent page that skips the PIN (§3, threat 1).
